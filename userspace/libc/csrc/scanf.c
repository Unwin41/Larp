/* scanf ailesi */
#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Girdi kaynağı: dizgi ya da FILE */
struct src {
    FILE *f;
    const unsigned char *s;
    size_t pos;
    size_t consumed;
    int eof;
};

static int next(struct src *in)
{
    int c;
    if (in->f) {
        c = fgetc(in->f);
    } else {
        c = in->s[in->pos] ? in->s[in->pos++] : EOF;
    }
    if (c == EOF)
        in->eof = 1;
    else
        in->consumed++;
    return c;
}

static void back(struct src *in, int c)
{
    if (c == EOF)
        return;
    in->consumed--;
    if (in->f)
        ungetc(c, in->f);
    else
        in->pos--;
}

enum { L_NONE, L_HH, L_H, L_L, L_LL, L_J, L_Z, L_T, L_LD };

static void store_int(void *p, int len, uintmax_t v)
{
    switch (len) {
    case L_HH: *(char *)p = (char)v; break;
    case L_H: *(short *)p = (short)v; break;
    case L_L: *(long *)p = (long)v; break;
    case L_LL: *(long long *)p = (long long)v; break;
    case L_J: *(intmax_t *)p = (intmax_t)v; break;
    case L_Z: *(size_t *)p = (size_t)v; break;
    case L_T: *(ptrdiff_t *)p = (ptrdiff_t)v; break;
    default: *(int *)p = (int)v; break;
    }
}

static int digit_val(int c)
{
    if (c >= '0' && c <= '9')
        return c - '0';
    c |= 32;
    if (c >= 'a' && c <= 'z')
        return c - 'a' + 10;
    return 99;
}

static int vscan(struct src *in, const char *fmt, va_list ap)
{
    int assigned = 0;
    int matched_any = 0;
    const unsigned char *p = (const unsigned char *)fmt;
    while (*p) {
        if (isspace(*p)) {
            int c;
            while (isspace(c = next(in)))
                ;
            back(in, c);
            p++;
            continue;
        }
        if (*p != '%' || p[1] == '%') {
            if (*p == '%')
                p++;
            int c = next(in);
            if (*p == '%') {
                while (isspace(c))
                    c = next(in);
            }
            if (c != *p) {
                back(in, c);
                goto done;
            }
            p++;
            continue;
        }
        p++;
        int suppress = 0;
        if (*p == '*') {
            suppress = 1;
            p++;
        }
        int width = 0;
        while (isdigit(*p))
            width = width * 10 + (*p++ - '0');
        int len = L_NONE;
        switch (*p) {
        case 'h':
            len = L_H;
            if (*++p == 'h')
                len = L_HH, p++;
            break;
        case 'l':
            len = L_L;
            if (*++p == 'l')
                len = L_LL, p++;
            break;
        case 'j': len = L_J, p++; break;
        case 'z': len = L_Z, p++; break;
        case 't': len = L_T, p++; break;
        case 'L': len = L_LD, p++; break;
        case 'q': len = L_LL, p++; break;
        }
        int conv = *p++;
        if (!conv)
            goto done;
        if (conv == 'n') {
            if (!suppress)
                store_int(va_arg(ap, void *), len, in->consumed);
            continue;
        }
        int c;
        /* %c ve %[ dışındakiler baştaki boşlukları atlar */
        if (conv != 'c' && conv != '[') {
            while (isspace(c = next(in)))
                ;
            back(in, c);
        }
        if (!width)
            width = conv == 'c' ? 1 : INT_MAX;
        switch (conv) {
        case 'd':
        case 'i':
        case 'u':
        case 'o':
        case 'x':
        case 'X':
        case 'p': {
            int base = conv == 'o' ? 8 : (conv == 'x' || conv == 'X' || conv == 'p') ? 16 : conv == 'i' ? 0 : 10;
            int neg = 0, n = 0, any = 0;
            uintmax_t v = 0;
            c = next(in);
            if ((c == '-' || c == '+') && n < width) {
                neg = c == '-';
                n++;
                c = next(in);
            }
            if (c == '0' && n < width) {
                any = 1;
                n++;
                c = next(in);
                if ((c | 32) == 'x' && (base == 0 || base == 16) && n < width) {
                    base = 16;
                    n++;
                    c = next(in);
                } else if (base == 0) {
                    base = 8;
                }
            }
            if (base == 0)
                base = 10;
            while (n < width && digit_val(c) < base) {
                v = v * (unsigned)base + (unsigned)digit_val(c);
                any = 1;
                n++;
                c = next(in);
            }
            back(in, c);
            if (!any)
                goto done;
            if (neg)
                v = -v;
            if (!suppress) {
                if (conv == 'p')
                    *va_arg(ap, void **) = (void *)(uintptr_t)v;
                else
                    store_int(va_arg(ap, void *), len, v);
                assigned++;
            }
            matched_any = 1;
            break;
        }
        case 'e':
        case 'E':
        case 'f':
        case 'F':
        case 'g':
        case 'G':
        case 'a':
        case 'A': {
            /* Geçerli bir sayı öneki topla, sonra strtod */
            char buf[512];
            int n = 0;
            c = next(in);
            if ((c == '-' || c == '+') && n < width) {
                buf[n++] = (char)c;
                c = next(in);
            }
            int hex = 0, digits = 0, seen_dot = 0, seen_exp = 0;
            if (c == '0' && n < width) {
                buf[n++] = (char)c;
                digits = 1;
                c = next(in);
                if ((c | 32) == 'x' && n < width) {
                    buf[n++] = (char)c;
                    hex = 1;
                    digits = 0;
                    c = next(in);
                }
            } else if ((c | 32) == 'i' || (c | 32) == 'n') {
                /* inf / infinity / nan */
                const char *word = (c | 32) == 'i' ? "infinity" : "nan";
                int k = 0;
                while (word[k] && n < width && (c | 32) == word[k]) {
                    buf[n++] = (char)c;
                    k++;
                    c = next(in);
                }
                back(in, c);
                if (k < 3)
                    goto done;
                buf[n] = 0;
                goto convert;
            }
            while (n < width && n < (int)sizeof buf - 1) {
                if (hex ? isxdigit(c) : isdigit(c)) {
                    digits++;
                } else if (c == '.' && !seen_dot && !seen_exp) {
                    seen_dot = 1;
                } else if (digits && !seen_exp && ((c | 32) == (hex ? 'p' : 'e'))) {
                    seen_exp = 1;
                    buf[n++] = (char)c;
                    c = next(in);
                    if ((c == '-' || c == '+') && n < width) {
                        buf[n++] = (char)c;
                        c = next(in);
                    }
                    continue;
                } else {
                    break;
                }
                buf[n++] = (char)c;
                c = next(in);
            }
            back(in, c);
            buf[n] = 0;
            if (!digits)
                goto done;
        convert:;
            char *end;
            double v = strtod(buf, &end);
            if (!suppress) {
                if (len == L_L)
                    *va_arg(ap, double *) = v;
                else if (len == L_LD)
                    *va_arg(ap, long double *) = v;
                else
                    *va_arg(ap, float *) = (float)v;
                assigned++;
            }
            matched_any = 1;
            break;
        }
        case 's': {
            char *d = suppress ? NULL : va_arg(ap, char *);
            int n = 0;
            while (n < width && (c = next(in)) != EOF && !isspace(c)) {
                if (d)
                    d[n] = (char)c;
                n++;
            }
            if (n < width)
                back(in, c);
            if (!n)
                goto done;
            if (d) {
                d[n] = 0;
                assigned++;
            }
            matched_any = 1;
            break;
        }
        case 'c': {
            char *d = suppress ? NULL : va_arg(ap, char *);
            int n = 0;
            while (n < width && (c = next(in)) != EOF) {
                if (d)
                    d[n] = (char)c;
                n++;
            }
            if (n < width)
                goto done;
            if (d)
                assigned++;
            matched_any = 1;
            break;
        }
        case '[': {
            unsigned char set[32] = {0};
            int invert = 0;
            if (*p == '^') {
                invert = 1;
                p++;
            }
            if (*p == ']') {
                set[']' >> 3] |= 1 << (']' & 7);
                p++;
            }
            while (*p && *p != ']') {
                if (p[1] == '-' && p[2] && p[2] != ']') {
                    for (int ch = p[0]; ch <= p[2]; ch++)
                        set[ch >> 3] |= (unsigned char)(1 << (ch & 7));
                    p += 3;
                } else {
                    set[*p >> 3] |= (unsigned char)(1 << (*p & 7));
                    p++;
                }
            }
            if (*p == ']')
                p++;
            char *d = suppress ? NULL : va_arg(ap, char *);
            int n = 0;
            while (n < width && (c = next(in)) != EOF) {
                int in_set = !!(set[c >> 3] & (1 << (c & 7)));
                if (in_set == invert) {
                    back(in, c);
                    break;
                }
                if (d)
                    d[n] = (char)c;
                n++;
            }
            if (!n)
                goto done;
            if (d) {
                d[n] = 0;
                assigned++;
            }
            matched_any = 1;
            break;
        }
        default:
            goto done;
        }
    }
done:
    if (!matched_any && !assigned && in->eof)
        return EOF;
    return assigned;
}

int vsscanf(const char *restrict s, const char *restrict fmt, va_list ap)
{
    struct src in = {NULL, (const unsigned char *)s, 0, 0, 0};
    return vscan(&in, fmt, ap);
}

int sscanf(const char *restrict s, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vsscanf(s, fmt, ap);
    va_end(ap);
    return r;
}

int vfscanf(FILE *restrict f, const char *restrict fmt, va_list ap)
{
    struct src in = {f, NULL, 0, 0, 0};
    return vscan(&in, fmt, ap);
}

int fscanf(FILE *restrict f, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vfscanf(f, fmt, ap);
    va_end(ap);
    return r;
}

int vscanf(const char *restrict fmt, va_list ap)
{
    return vfscanf(stdin, fmt, ap);
}

int scanf(const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vfscanf(stdin, fmt, ap);
    va_end(ap);
    return r;
}
