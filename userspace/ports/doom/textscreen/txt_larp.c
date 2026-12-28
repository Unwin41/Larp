//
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
//
// Text mode emulation in SDL; çizim ve pencere <larp/pencere.h> ile
//

#include "SDL.h"

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "doomkeys.h"

#include "txt_main.h"
#include "txt_sdl.h"
#include "txt_utf8.h"

#if defined(_MSC_VER) && !defined(__cplusplus)
#define inline __inline
#endif

typedef struct
{
    const char *name;
    const uint8_t *data;
    unsigned int w;
    unsigned int h;
} txt_font_t;

// Fonts:

#include "fonts/small.h"
#include "fonts/normal.h"
#include "fonts/large.h"
#include "fonts/codepage.h"

// Time between character blinks in ms

#define BLINK_PERIOD 250

SDL_Window *TXT_SDLWindow;
static char window_title[128] = "DOOM"; // pencere açılmadan da verilebilir
static unsigned char *screendata;

// Sol üst köşe ve büyütme (tam sayı kat)
static int origin_x, origin_y, zoom = 1;
static int last_w, last_h;

// Current input mode.
static txt_input_mode_t input_mode = TXT_INPUT_NORMAL;

static TxtSDLEventCallbackFunc event_callback;
static void *event_callback_data;

// Font we are using:
static const txt_font_t *font;

// Mapping from SDL keyboard scancode to internal key code.
static const int scancode_translate_table[] = SCANCODE_TO_KEYS_ARRAY;

// String names of keys. This is a fallback; we usually use the SDL API.
static const struct {
    int key;
    const char *name;
} key_names[] = KEY_NAMES_ARRAY;

// Unicode key mapping; see codepage.h.
static short code_page_to_unicode[] = CODE_PAGE_TO_UNICODE;

// Yazı tipinde Türkçe harflerin altısı yok: eldekilerden türetilip CP857'deki
// (Türkçe DOS kod sayfası) yerlerine konur.

static txt_font_t turkish_font;

static uint8_t *Glyph(uint8_t *data, int c)
{
    return data + c * turkish_font.h;
}

static void MakeTurkishGlyphs(void)
{
    static const struct { uint8_t code; short unicode; char base; } letters[] = {
        { 0x8d, 0x131, 'i' }, { 0x98, 0x130, 'I' }, { 0x9e, 0x15e, 'S' },
        { 0x9f, 0x15f, 's' }, { 0xa6, 0x11e, 'G' }, { 0xa7, 0x11f, 'g' },
    };
    const int h = normal_font.h;
    uint8_t *data;
    int i, y, first, last;

    if (turkish_font.data != NULL)
        return;
    turkish_font = normal_font;
    data = malloc(256 * h);
    memcpy(data, normal_font.data, 256 * h);
    turkish_font.data = data;

    for (i = 0; i < (int) (sizeof(letters) / sizeof(*letters)); ++i)
    {
        uint8_t *g = Glyph(data, letters[i].code);
        const uint8_t *cedilla = Glyph(data, 0x87); // ç

        memcpy(g, Glyph(data, letters[i].base), h);
        code_page_to_unicode[letters[i].code] = letters[i].unicode;
        for (first = 0; g[first] == 0; ++first);
        for (last = h - 1; g[last] == 0; --last);

        switch (letters[i].unicode)
        {
            case 0x131: // noktayı sil
                for (y = first; g[y] != 0; ++y)
                    g[y] = 0;
                break;
            case 0x15e:
            case 0x15f: // ç'nin çengeli
                memcpy(g + last + 1, cedilla + last + 1, h - last - 1);
                break;
            case 0x130:
            case 0x11e: // büyük harfi bir satır kısalt, üstüne işaret koy
                memmove(g + first + 1, g + first, 3);
                g[first] = 0;
                g[first - 1] = letters[i].unicode == 0x130 ? 0x18 : 0x1c;
                g[first - 2] = letters[i].unicode == 0x130 ? 0x18 : 0x22;
                break;
            case 0x11f:
                g[first - 2] = 0x1c;
                g[first - 3] = 0x22;
                break;
        }
    }
}

static uint32_t colors[16];
static const uint32_t ega_colors[16] =
{
    0x000000, 0x0000aa, 0x00aa00, 0x00aaaa, 0xaa0000, 0xaa00aa, 0xaa5500, 0xaaaaaa,
    0x555555, 0x5555ff, 0x55ff55, 0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
};

//
// Initialize text mode screen
//
// Returns 1 if successful, 0 if an error occurred
//

int TXT_Init(void)
{
    int w, h;

    MakeTurkishGlyphs();
    font = &turkish_font;
    larp_window_set_icon(LARP_ICON_DOOM);
    TXT_SDLWindow = larp_window_open(window_title, TXT_SCREEN_W * font->w, TXT_SCREEN_H * font->h, 0);
    if (TXT_SDLWindow == NULL)
        return 0;
    larp_window_screen_size(TXT_SDLWindow, &w, &h);
    if (w < TXT_SCREEN_W * (int) normal_font.w || h < TXT_SCREEN_H * (int) normal_font.h)
        font = &small_font;
    LarpSDL_SetWindow(TXT_SDLWindow);

    memcpy(colors, ega_colors, sizeof(colors));
    screendata = calloc(TXT_SCREEN_W * TXT_SCREEN_H, 2);
    last_w = last_h = 0;

    return 1;
}

void TXT_Shutdown(void)
{
    free(screendata);
    screendata = NULL;
    LarpSDL_SetWindow(NULL);
    larp_window_close(TXT_SDLWindow);
    TXT_SDLWindow = NULL;
}

void TXT_SetColor(txt_color_t color, int r, int g, int b)
{
    colors[color] = r << 16 | g << 8 | b;
}

unsigned char *TXT_GetScreenData(void)
{
    return screendata;
}

static inline void UpdateCharacter(const larp_surface *s, int x, int y)
{
    const uint8_t *p = &screendata[(y * TXT_SCREEN_W + x) * 2];
    unsigned int character = p[0];
    int fg = p[1] & 0xf;
    int bg = (p[1] >> 4) & 0xf;
    unsigned int x1, y1, bit = 0;
    int i, j;

    if (bg & 0x8)
    {
        // blinking

        bg &= ~0x8;

        if (((SDL_GetTicks() / BLINK_PERIOD) % 2) == 0)
        {
            fg = bg;
        }
    }

    p = &font->data[(character * font->w * font->h) / 8];

    for (y1 = 0; y1 < font->h; ++y1)
    {
        for (x1 = 0; x1 < font->w; ++x1)
        {
            uint32_t c = colors[*p & (1 << bit) ? fg : bg];
            int px = origin_x + (x * (int) font->w + x1) * zoom;
            int py = origin_y + (y * (int) font->h + y1) * zoom;

            if (++bit == 8)
            {
                ++p;
                bit = 0;
            }
            for (j = py; j < py + zoom; ++j)
            {
                for (i = px; i < px + zoom; ++i)
                {
                    if (i >= 0 && j >= 0 && i < s->width && j < s->height)
                        s->pixels[j * s->stride + i] = c;
                }
            }
        }
    }
}

static int LimitToRange(int val, int min, int max)
{
    if (val < min)
    {
        return min;
    }
    else if (val > max)
    {
        return max;
    }
    else
    {
        return val;
    }
}

void TXT_UpdateScreenArea(int x, int y, int w, int h)
{
    larp_surface s;
    int x1, y1;
    int x_end;
    int y_end;

    larp_window_surface(TXT_SDLWindow, &s);
    if (s.pixels == NULL)
        return;
    if (s.width != last_w || s.height != last_h)
    {
        last_w = s.width;
        last_h = s.height;
        zoom = last_w / (int) (TXT_SCREEN_W * font->w);
        if (zoom > last_h / (int) (TXT_SCREEN_H * font->h))
            zoom = last_h / (int) (TXT_SCREEN_H * font->h);
        if (zoom < 1)
            zoom = 1;
        origin_x = (last_w - (int) (TXT_SCREEN_W * font->w) * zoom) / 2;
        origin_y = (last_h - (int) (TXT_SCREEN_H * font->h) * zoom) / 2;
        memset(s.pixels, 0, (size_t) s.stride * s.height * sizeof(*s.pixels));
        x = y = 0;
        w = TXT_SCREEN_W;
        h = TXT_SCREEN_H;
    }

    x_end = LimitToRange(x + w, 0, TXT_SCREEN_W);
    y_end = LimitToRange(y + h, 0, TXT_SCREEN_H);
    x = LimitToRange(x, 0, TXT_SCREEN_W);
    y = LimitToRange(y, 0, TXT_SCREEN_H);

    for (y1=y; y1<y_end; ++y1)
    {
        for (x1=x; x1<x_end; ++x1)
        {
            UpdateCharacter(&s, x1, y1);
        }
    }

    larp_window_present(TXT_SDLWindow);
}

void TXT_UpdateScreen(void)
{
    TXT_UpdateScreenArea(0, 0, TXT_SCREEN_W, TXT_SCREEN_H);
}

void TXT_GetMousePosition(int *x, int *y)
{
    SDL_GetMouseState(x, y);
    *x = LimitToRange((*x - origin_x) / (int) (font->w * zoom), 0, TXT_SCREEN_W - 1);
    *y = LimitToRange((*y - origin_y) / (int) (font->h * zoom), 0, TXT_SCREEN_H - 1);
}

//
// Translates the SDL key
//

// XXX: duplicate from doomtype.h
#define arrlen(array) (sizeof(array) / sizeof(*array))

static int TranslateScancode(SDL_Scancode scancode)
{
    switch (scancode)
    {
        case SDL_SCANCODE_LCTRL:
        case SDL_SCANCODE_RCTRL:
            return KEY_RCTRL;

        case SDL_SCANCODE_LSHIFT:
        case SDL_SCANCODE_RSHIFT:
            return KEY_RSHIFT;

        case SDL_SCANCODE_LALT:
            return KEY_LALT;

        case SDL_SCANCODE_RALT:
            return KEY_RALT;

        default:
            if (scancode < arrlen(scancode_translate_table))
            {
                return scancode_translate_table[scancode];
            }
            else
            {
                return 0;
            }
    }
}

static int TranslateKeysym(const SDL_Keysym *sym)
{
    int translated;

    // We cheat here and make use of TranslateScancode. The range of keys
    // associated with printable characters is pretty contiguous, so if it's
    // inside that range we want the localized version of the key instead.
    translated = TranslateScancode(sym->scancode);

    if (translated >= 0x20 && translated < 0x7f)
    {
        return sym->sym;
    }
    else
    {
        return translated;
    }
}

// Convert an SDL button index to textscreen button index.
//
// Note special cases because 2 == mid in SDL, 3 == mid in textscreen/setup

static int SDLButtonToTXTButton(int button)
{
    switch (button)
    {
        case SDL_BUTTON_LEFT:
            return TXT_MOUSE_LEFT;
        case SDL_BUTTON_RIGHT:
            return TXT_MOUSE_RIGHT;
        case SDL_BUTTON_MIDDLE:
            return TXT_MOUSE_MIDDLE;
        default:
            return TXT_MOUSE_BASE + button + 1;
    }
}

// Convert an SDL wheel motion to a textscreen button index.

static int SDLWheelToTXTButton(const SDL_MouseWheelEvent *wheel)
{
    if (wheel->y <= 0)
    {
        return TXT_MOUSE_SCROLLDOWN;
    }
    else
    {
        return TXT_MOUSE_SCROLLUP;
    }
}

static int MouseHasMoved(void)
{
    static int last_x = 0, last_y = 0;
    int x, y;

    TXT_GetMousePosition(&x, &y);

    if (x != last_x || y != last_y)
    {
        last_x = x; last_y = y;
        return 1;
    }
    else
    {
        return 0;
    }
}

signed int TXT_GetChar(void)
{
    SDL_Event ev;

    while (SDL_PollEvent(&ev))
    {
        // If there is an event callback, allow it to intercept this
        // event.

        if (event_callback != NULL)
        {
            if (event_callback(&ev, event_callback_data))
            {
                continue;
            }
        }

        // Process the event.

        switch (ev.type)
        {
            case SDL_MOUSEBUTTONDOWN:
                if (ev.button.button < TXT_MAX_MOUSE_BUTTONS)
                {
                    return SDLButtonToTXTButton(ev.button.button);
                }
                break;

            case SDL_MOUSEWHEEL:
                return SDLWheelToTXTButton(&ev.wheel);

            case SDL_KEYDOWN:
                switch (input_mode)
                {
                    case TXT_INPUT_RAW:
                        return TranslateScancode(ev.key.keysym.scancode);
                    case TXT_INPUT_NORMAL:
                        return TranslateKeysym(&ev.key.keysym);
                    case TXT_INPUT_TEXT:
                        // We ignore key inputs in this mode, except for a
                        // few special cases needed during text input:
                        if (ev.key.keysym.sym == SDLK_ESCAPE
                         || ev.key.keysym.sym == SDLK_BACKSPACE
                         || ev.key.keysym.sym == SDLK_RETURN)
                        {
                            return TranslateKeysym(&ev.key.keysym);
                        }
                        break;
                }
                break;

            case SDL_TEXTINPUT:
                if (input_mode == TXT_INPUT_TEXT)
                {
                    // TODO: Support input of more than just the first char?
                    const char *p = ev.text.text;
                    int result = TXT_DecodeUTF8(&p);
                    // 0-127 is ASCII, but we map non-ASCII Unicode chars into
                    // a higher range to avoid conflicts with special keys.
                    return TXT_UNICODE_TO_KEY(result);
                }
                break;

            case SDL_QUIT:
                // Quit = escape
                return 27;

            case SDL_MOUSEMOTION:
                if (MouseHasMoved())
                {
                    return 0;
                }

            case SDL_WINDOWEVENT:
                // Boyut değişti: çağıran ekranı yeniden çizsin
                return 0;

            default:
                break;
        }
    }

    return -1;
}

int TXT_GetModifierState(txt_modifier_t mod)
{
    SDL_Keymod state;

    state = SDL_GetModState();

    switch (mod)
    {
        case TXT_MOD_SHIFT:
            return (state & KMOD_SHIFT) != 0;
        case TXT_MOD_CTRL:
            return (state & KMOD_CTRL) != 0;
        case TXT_MOD_ALT:
            return (state & KMOD_ALT) != 0;
        default:
            return 0;
    }
}

int TXT_UnicodeCharacter(unsigned int c)
{
    unsigned int i;

    // Check the code page mapping to see if this character maps
    // to anything.

    for (i = 0; i < arrlen(code_page_to_unicode); ++i)
    {
        if (code_page_to_unicode[i] == c)
        {
            return i;
        }
    }

    return -1;
}

static const char *NameForKey(int key)
{
    int i;

    // Overrides purely for aesthetical reasons, so that default
    // window accelerator keys match those of setup.exe.
    switch (key)
    {
        case KEY_ESCAPE: return "ESC";
        case KEY_ENTER:  return "ENTER";
        default:
            break;
    }

    // Use US English fallback names, if the localized name is too long,
    // not found in the scancode table, or contains unprintable chars
    // (non-extended ASCII character set):
    for (i = 0; i < arrlen(key_names); ++i)
    {
        if (key_names[i].key == key)
        {
            return key_names[i].name;
        }
    }

    return NULL;
}

void TXT_GetKeyDescription(int key, char *buf, size_t buf_len)
{
    const char *keyname;
    int i;

    keyname = NameForKey(key);

    if (keyname != NULL)
    {
        TXT_StringCopy(buf, keyname, buf_len);

        // Key description should be all-uppercase to match setup.exe.
        for (i = 0; buf[i] != '\0'; ++i)
        {
            buf[i] = toupper(buf[i]);
        }
    }
    else
    {
        TXT_snprintf(buf, buf_len, "??%i", key);
    }
}

// Searches the desktop screen buffer to determine whether there are any
// blinking characters.

int TXT_ScreenHasBlinkingChars(void)
{
    int x, y;
    unsigned char *p;

    // Check all characters in screen buffer

    for (y=0; y<TXT_SCREEN_H; ++y)
    {
        for (x=0; x<TXT_SCREEN_W; ++x) 
        {
            p = &screendata[(y * TXT_SCREEN_W + x) * 2];

            if (p[1] & 0x80)
            {
                // This character is blinking

                return 1;
            }
        }
    }

    // None found

    return 0;
}

// Sleeps until an event is received, the screen needs to be redrawn, 
// or until timeout expires (if timeout != 0)

void TXT_Sleep(int timeout)
{
    if (TXT_ScreenHasBlinkingChars())
    {
        int time_to_next_blink;

        time_to_next_blink = BLINK_PERIOD - (SDL_GetTicks() % BLINK_PERIOD);

        // There are blinking characters on the screen, so we 
        // must time out after a while
       
        if (timeout == 0 || timeout > time_to_next_blink)
        {
            // Add one so it is always positive

            timeout = time_to_next_blink + 1;
        }
    }

    LarpSDL_WaitEvent(timeout == 0 ? -1 : timeout);
}

void TXT_SetInputMode(txt_input_mode_t mode)
{
    input_mode = mode;
}

void TXT_SetWindowTitle(const char *title)
{
    TXT_snprintf(window_title, sizeof(window_title), "%s", title);
    if (TXT_SDLWindow != NULL)
        larp_window_set_title(TXT_SDLWindow, title);
}

void TXT_SDL_SetEventCallback(TxtSDLEventCallbackFunc callback, void *user_data)
{
    event_callback = callback;
    event_callback_data = user_data;
}

// Safe string functions.

void TXT_StringCopy(char *dest, const char *src, size_t dest_len)
{
    if (dest_len < 1)
    {
        return;
    }

    dest[dest_len - 1] = '\0';
    strncpy(dest, src, dest_len - 1);
}

void TXT_StringConcat(char *dest, const char *src, size_t dest_len)
{
    size_t offset;

    offset = strlen(dest);
    if (offset > dest_len)
    {
        offset = dest_len;
    }

    TXT_StringCopy(dest + offset, src, dest_len - offset);
}

// On Windows, vsnprintf() is _vsnprintf().
#ifdef _WIN32
#if _MSC_VER < 1400 /* not needed for Visual Studio 2008 */
#define vsnprintf _vsnprintf
#endif
#endif

// Safe, portable vsnprintf().
int TXT_vsnprintf(char *buf, size_t buf_len, const char *s, va_list args)
{
    int result;

    if (buf_len < 1)
    {
        return 0;
    }

    // Windows (and other OSes?) has a vsnprintf() that doesn't always
    // append a trailing \0. So we must do it, and write into a buffer
    // that is one byte shorter; otherwise this function is unsafe.
    result = vsnprintf(buf, buf_len, s, args);

    // If truncated, change the final char in the buffer to a \0.
    // A negative result indicates a truncated buffer on Windows.
    if (result < 0 || result >= buf_len)
    {
        buf[buf_len - 1] = '\0';
        result = buf_len - 1;
    }

    return result;
}

// Safe, portable snprintf().
int TXT_snprintf(char *buf, size_t buf_len, const char *s, ...)
{
    va_list args;
    int result;
    va_start(args, s);
    result = TXT_vsnprintf(buf, buf_len, s, args);
    va_end(args);
    return result;
}

