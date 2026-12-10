/* printf ailesinin ortak biçimlendiricisi. Kayan nokta sayıları Rust
 * tarafındaki __larp_fmt_fp ile tam (doğru yuvarlanmış) biçimlendirilir. */
#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#include "stdio_impl.h"

extern size_t __larp_fmt_fp(double v, int conv, int prec, int alt, char *out, size_t cap);
extern int __signbit(double x);

#define FL_LEFT 1
#define FL_PLUS 2
#define FL_SPACE 4
#define FL_ALT 8
#define FL_ZERO 16

enum { L_NONE, L_HH, L_H, L_L, L_LL, L_J, L_Z, L_T, L_LD };

static void out(struct __sink *s, const char *p, size_t n)
{
    if (n) {
        s->put(s, p, n);
        s->count += n;
    }
}

static void pad(struct __sink *s, char c, int n)
{
    char buf[64];
    if (n <= 0)
        return;
    memset(buf, c, sizeof buf);
    while (n > 0) {
        int k = n < (int)sizeof buf ? n : (int)sizeof buf;
        out(s, buf, (size_t)k);
        n -= k;
    }
}

/* Önek + (sıfır dolgusu) + gövde, genişliğe göre hizalanmış */
static void emit(struct __sink *s, int flags, int width, const char *prefix, size_t plen, int zeros, const char *body,
                 size_t blen)
{
    int total = (int)(plen + blen) + (zeros > 0 ? zeros : 0);
    if (!(flags & FL_LEFT))
        pad(s, ' ', width - total);
    out(s, prefix, plen);
    pad(s, '0', zeros);
    out(s, body, blen);
    if (flags & FL_LEFT)
        pad(s, ' ', width - total);
}

static void fmt_int(struct __sink *s, uintmax_t v, int neg, int base, int upper, int flags, int width, int prec,
                    int conv)
{
    char buf[72];
    char *end = buf + sizeof buf, *p = end;
    const char *digits = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    while (v) {
        *--p = digits[v % (unsigned)base];
        v /= (unsigned)base;
    }
    size_t len = (size_t)(end - p);
    if (prec < 0 && len == 0) {
        *--p = '0';
        len = 1;
    }
    char prefix[4];
    size_t plen = 0;
    if (neg)
        prefix[plen++] = '-';
    else if (flags & FL_PLUS && (conv == 'd' || conv == 'i'))
        prefix[plen++] = '+';
    else if (flags & FL_SPACE && (conv == 'd' || conv == 'i'))
        prefix[plen++] = ' ';
    if (flags & FL_ALT) {
        if (base == 16 && len && !(len == 1 && *p == '0')) {
            prefix[plen++] = '0';
            prefix[plen++] = upper ? 'X' : 'x';
        } else if (base == 8 && prec <= (int)len && (len == 0 || *p != '0')) {
            prefix[plen++] = '0';
        }
    }
    if (conv == 'p' && len) {
        prefix[plen++] = '0';
        prefix[plen++] = 'x';
    }
    int zeros = 0;
    if (prec >= 0)
        zeros = prec - (int)len;
    else if (flags & FL_ZERO && !(flags & FL_LEFT))
        zeros = width - (int)(plen + len);
    emit(s, flags, width, prefix, plen, zeros, p, len);
}

static void fmt_float(struct __sink *s, double v, int conv, int flags, int width, int prec)
{
    char small[512];
    char *buf = small;
    int lower = conv | 32;
    int upper = conv != lower;
    size_t n = __larp_fmt_fp(v, lower, prec, !!(flags & FL_ALT), buf, sizeof small);
    if (n > sizeof small) {
        buf = malloc(n);
        if (!buf) {
            s->err = 1;
            return;
        }
        __larp_fmt_fp(v, lower, prec, !!(flags & FL_ALT), buf, n);
    }
    if (upper)
        for (size_t i = 0; i < n; i++)
            if (buf[i] >= 'a' && buf[i] <= 'z')
                buf[i] = (char)(buf[i] - 32);
    char prefix[4];
    size_t plen = 0;
    if (__signbit(v))
        prefix[plen++] = '-';
    else if (flags & FL_PLUS)
        prefix[plen++] = '+';
    else if (flags & FL_SPACE)
        prefix[plen++] = ' ';
    const char *body = buf;
    size_t blen = n;
    int finite = v == v && v - v == 0;
    /* %a: "0x" öneki sıfır dolgusundan önce gelir */
    if (lower == 'a' && finite && n >= 2) {
        prefix[plen++] = body[0];
        prefix[plen++] = body[1];
        body += 2;
        blen -= 2;
    }
    int zeros = 0;
    if (flags & FL_ZERO && !(flags & FL_LEFT) && finite)
        zeros = width - (int)(plen + blen);
    emit(s, flags, width, prefix, plen, zeros, body, blen);
    if (buf != small)
        free(buf);
}

/* Bir Unicode kod noktasını UTF-8 olarak yazar; bayt sayısı */
static int utf8(char *b, unsigned c)
{
    if (c < 0x80) {
        b[0] = (char)c;
        return 1;
    }
    if (c < 0x800) {
        b[0] = (char)(0xc0 | c >> 6);
        b[1] = (char)(0x80 | (c & 0x3f));
        return 2;
    }
    if (c < 0x10000) {
        b[0] = (char)(0xe0 | c >> 12);
        b[1] = (char)(0x80 | ((c >> 6) & 0x3f));
        b[2] = (char)(0x80 | (c & 0x3f));
        return 3;
    }
    b[0] = (char)(0xf0 | c >> 18);
    b[1] = (char)(0x80 | ((c >> 12) & 0x3f));
    b[2] = (char)(0x80 | ((c >> 6) & 0x3f));
    b[3] = (char)(0x80 | (c & 0x3f));
    return 4;
}

int __vformat(struct __sink *s, const char *fmt, va_list ap_in)
{
    va_list ap;
    va_copy(ap, ap_in);
    int saved_errno = errno;
    const char *p = fmt;
    while (*p) {
        if (*p != '%') {
            const char *q = strchrnul(p, '%');
            out(s, p, (size_t)(q - p));
            p = q;
            continue;
        }
        p++;
        if (*p == '%') {
            out(s, "%", 1);
            p++;
            continue;
        }
        int flags = 0;
        for (;; p++) {
            if (*p == '-')
                flags |= FL_LEFT;
            else if (*p == '+')
                flags |= FL_PLUS;
            else if (*p == ' ')
                flags |= FL_SPACE;
            else if (*p == '#')
                flags |= FL_ALT;
            else if (*p == '0')
                flags |= FL_ZERO;
            else if (*p == '\'')
                ;
            else
                break;
        }
        int width = 0;
        if (*p == '*') {
            width = va_arg(ap, int);
            if (width < 0) {
                flags |= FL_LEFT;
                width = -width;
            }
            p++;
        } else {
            while (*p >= '0' && *p <= '9')
                width = width * 10 + (*p++ - '0');
        }
        int prec = -1;
        if (*p == '.') {
            p++;
            if (*p == '*') {
                prec = va_arg(ap, int);
                if (prec < 0)
                    prec = -1;
                p++;
            } else {
                prec = 0;
                while (*p >= '0' && *p <= '9')
                    prec = prec * 10 + (*p++ - '0');
            }
        }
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
        case 'q':
            len = L_LL, p++;
            break;
        case 'j':
            len = L_J, p++;
            break;
        case 'z':
            len = L_Z, p++;
            break;
        case 't':
            len = L_T, p++;
            break;
        case 'L':
            len = L_LD, p++;
            break;
        }
        int conv = *p;
        if (!conv)
            break;
        p++;
        switch (conv) {
        case 'd':
        case 'i': {
            intmax_t v;
            switch (len) {
            case L_HH: v = (signed char)va_arg(ap, int); break;
            case L_H: v = (short)va_arg(ap, int); break;
            case L_L: v = va_arg(ap, long); break;
            case L_LL: v = va_arg(ap, long long); break;
            case L_J: v = va_arg(ap, intmax_t); break;
            case L_Z: v = va_arg(ap, ptrdiff_t); break;
            case L_T: v = va_arg(ap, ptrdiff_t); break;
            default: v = va_arg(ap, int); break;
            }
            uintmax_t u = v < 0 ? -(uintmax_t)v : (uintmax_t)v;
            fmt_int(s, u, v < 0, 10, 0, flags, width, prec, conv);
            break;
        }
        case 'u':
        case 'o':
        case 'x':
        case 'X':
        case 'b':
        case 'B': {
            uintmax_t v;
            switch (len) {
            case L_HH: v = (unsigned char)va_arg(ap, unsigned); break;
            case L_H: v = (unsigned short)va_arg(ap, unsigned); break;
            case L_L: v = va_arg(ap, unsigned long); break;
            case L_LL: v = va_arg(ap, unsigned long long); break;
            case L_J: v = va_arg(ap, uintmax_t); break;
            case L_Z: v = va_arg(ap, size_t); break;
            case L_T: v = (uintmax_t)va_arg(ap, ptrdiff_t); break;
            default: v = va_arg(ap, unsigned); break;
            }
            int base = conv == 'u' ? 10 : conv == 'o' ? 8 : (conv | 32) == 'b' ? 2 : 16;
            fmt_int(s, v, 0, base, conv == 'X', flags, width, prec, conv);
            break;
        }
        case 'p': {
            void *v = va_arg(ap, void *);
            if (!v) {
                emit(s, flags, width, "", 0, 0, "(nil)", 5);
                break;
            }
            fmt_int(s, (uintptr_t)v, 0, 16, 0, flags & ~FL_ALT, width, prec, 'p');
            break;
        }
        case 'c': {
            char b[4];
            int n = 1;
            if (len == L_L)
                n = utf8(b, (unsigned)va_arg(ap, wint_t));
            else
                b[0] = (char)va_arg(ap, int);
            emit(s, flags, width, "", 0, 0, b, (size_t)n);
            break;
        }
        case 's': {
            if (len == L_L) {
                const wchar_t *w = va_arg(ap, const wchar_t *);
                if (!w)
                    w = L"(null)";
                char tmp[1024];
                size_t n = 0;
                for (; *w && n + 4 < sizeof tmp; w++) {
                    char b[4];
                    int k = utf8(b, (unsigned)*w);
                    if (prec >= 0 && n + (size_t)k > (size_t)prec)
                        break;
                    memcpy(tmp + n, b, (size_t)k);
                    n += (size_t)k;
                }
                emit(s, flags, width, "", 0, 0, tmp, n);
                break;
            }
            const char *v = va_arg(ap, const char *);
            if (!v)
                v = "(null)";
            size_t n = prec >= 0 ? strnlen(v, (size_t)prec) : strlen(v);
            emit(s, flags, width, "", 0, 0, v, n);
            break;
        }
        case 'm': {
            const char *v = strerror(saved_errno);
            emit(s, flags, width, "", 0, 0, v, strlen(v));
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
            double v = len == L_LD ? (double)va_arg(ap, long double) : va_arg(ap, double);
            fmt_float(s, v, conv, flags, width, prec);
            break;
        }
        case 'n': {
            void *ptr = va_arg(ap, void *);
            switch (len) {
            case L_HH: *(signed char *)ptr = (signed char)s->count; break;
            case L_H: *(short *)ptr = (short)s->count; break;
            case L_L: *(long *)ptr = (long)s->count; break;
            case L_LL: *(long long *)ptr = (long long)s->count; break;
            case L_Z: *(size_t *)ptr = s->count; break;
            default: *(int *)ptr = (int)s->count; break;
            }
            break;
        }
        default:
            /* Bilinmeyen dönüşüm: olduğu gibi yaz */
            out(s, "%", 1);
            out(s, p - 1, 1);
            break;
        }
    }
    va_end(ap);
    if (s->count > INT_MAX) {
        errno = EOVERFLOW;
        return -1;
    }
    return (int)s->count;
}
