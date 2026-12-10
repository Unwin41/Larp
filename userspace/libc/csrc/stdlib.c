/* stdlib.h: çıkış, ortam, sayı ayrıştırma, sıralama, rastgele sayılar */
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <wchar.h>

#include "stdio_impl.h"

extern int __larp_open(const char *path, int flags, unsigned mode);

/* ───────────────────────── Çıkış ───────────────────────── */

#define ATEXIT_MAX 64
static void (*atexit_fns[ATEXIT_MAX])(void);
static int atexit_count;
static void (*quick_fns[ATEXIT_MAX])(void);
static int quick_count;

int atexit(void (*fn)(void))
{
    if (atexit_count == ATEXIT_MAX)
        return -1;
    atexit_fns[atexit_count++] = fn;
    return 0;
}

int at_quick_exit(void (*fn)(void))
{
    if (quick_count == ATEXIT_MAX)
        return -1;
    quick_fns[quick_count++] = fn;
    return 0;
}

void exit(int status)
{
    while (atexit_count > 0)
        atexit_fns[--atexit_count]();
    __flush_all();
    _Exit(status);
}

void quick_exit(int status)
{
    while (quick_count > 0)
        quick_fns[--quick_count]();
    _Exit(status);
}

void abort(void)
{
    __flush_all();
    signal(SIGABRT, SIG_DFL);
    raise(SIGABRT);
    _Exit(128 + SIGABRT);
}

void __assert_fail(const char *expr, const char *file, int line, const char *func)
{
    fprintf(stderr, "%s:%d: %s: doğrulama başarısız: %s\n", file, line, func, expr);
    abort();
}

/* ───────────────────────── Ortam ───────────────────────── */

char **environ;
/* setenv ile ayrılan dizgiler ve dizinin kendisi bizimse */
static int environ_owned;

char *getenv(const char *name)
{
    size_t n = strlen(name);
    if (!environ || !n || strchr(name, '='))
        return NULL;
    for (char **e = environ; *e; e++)
        if (strncmp(*e, name, n) == 0 && (*e)[n] == '=')
            return *e + n + 1;
    return NULL;
}

static int env_count(void)
{
    int n = 0;
    if (environ)
        while (environ[n])
            n++;
    return n;
}

/* `kv` dizgisini ("AD=değer") ortama koyar; aynı adlı girdinin yerini alır. */
static int env_put(char *kv, size_t namelen)
{
    int n = env_count();
    for (int i = 0; i < n; i++) {
        if (strncmp(environ[i], kv, namelen) == 0 && environ[i][namelen] == '=') {
            environ[i] = kv;
            return 0;
        }
    }
    char **ne = malloc(sizeof(char *) * (size_t)(n + 2));
    if (!ne)
        return -1;
    if (n)
        memcpy(ne, environ, sizeof(char *) * (size_t)n);
    ne[n] = kv;
    ne[n + 1] = NULL;
    if (environ_owned)
        free(environ);
    environ = ne;
    environ_owned = 1;
    return 0;
}

int setenv(const char *name, const char *value, int overwrite)
{
    size_t n = name ? strlen(name) : 0;
    if (!n || strchr(name, '=')) {
        errno = EINVAL;
        return -1;
    }
    if (!overwrite && getenv(name))
        return 0;
    size_t vl = strlen(value);
    char *kv = malloc(n + vl + 2);
    if (!kv)
        return -1;
    memcpy(kv, name, n);
    kv[n] = '=';
    memcpy(kv + n + 1, value, vl + 1);
    if (env_put(kv, n)) {
        free(kv);
        return -1;
    }
    return 0;
}

int putenv(char *s)
{
    char *eq = strchr(s, '=');
    if (!eq) {
        unsetenv(s);
        return 0;
    }
    return env_put(s, (size_t)(eq - s));
}

int unsetenv(const char *name)
{
    size_t n = name ? strlen(name) : 0;
    if (!n || strchr(name, '=')) {
        errno = EINVAL;
        return -1;
    }
    if (!environ)
        return 0;
    int j = 0;
    for (int i = 0; environ[i]; i++)
        if (!(strncmp(environ[i], name, n) == 0 && environ[i][n] == '='))
            environ[j++] = environ[i];
    environ[j] = NULL;
    return 0;
}

int clearenv(void)
{
    if (environ_owned)
        free(environ);
    environ = calloc(1, sizeof(char *));
    environ_owned = 1;
    return 0;
}

int system(const char *cmd)
{
    if (!cmd)
        return access("/bin/lsh", X_OK) == 0;
    char *argv[] = {"lsh", "-c", (char *)cmd, NULL};
    pid_t pid;
    __flush_all();
    int e = posix_spawn(&pid, "/bin/lsh", NULL, NULL, argv, environ);
    if (e) {
        errno = e;
        return -1;
    }
    int st;
    while (waitpid(pid, &st, 0) < 0)
        if (errno != EINTR)
            return -1;
    return st;
}

/* ───────────────────────── Geçici dosya adları ───────────────────────── */

static int fill_template(char *tmpl, int suffix)
{
    size_t n = strlen(tmpl);
    if (n < 6 + (size_t)suffix || memcmp(tmpl + n - suffix - 6, "XXXXXX", 6)) {
        errno = EINVAL;
        return -1;
    }
    static const char chars[] = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    unsigned char r[6];
    arc4random_buf(r, sizeof r);
    for (int i = 0; i < 6; i++)
        tmpl[n - suffix - 6 + i] = chars[r[i] % (sizeof chars - 1)];
    return 0;
}

int mkstemp(char *tmpl)
{
    for (int i = 0; i < 100; i++) {
        if (fill_template(tmpl, 0))
            return -1;
        int fd = __larp_open(tmpl, O_RDWR | O_CREAT | O_EXCL, 0600);
        if (fd >= 0 || errno != EEXIST)
            return fd;
    }
    errno = EEXIST;
    return -1;
}

char *mktemp(char *tmpl)
{
    for (int i = 0; i < 100; i++) {
        if (fill_template(tmpl, 0)) {
            *tmpl = 0;
            return tmpl;
        }
        if (access(tmpl, F_OK) != 0)
            return tmpl;
    }
    *tmpl = 0;
    return tmpl;
}

char *mkdtemp(char *tmpl)
{
    for (int i = 0; i < 100; i++) {
        if (fill_template(tmpl, 0))
            return NULL;
        if (mkdir(tmpl, 0700) == 0)
            return tmpl;
        if (errno != EEXIST)
            return NULL;
    }
    return NULL;
}

/* ───────────────────────── Tamsayı ayrıştırma ───────────────────────── */

static int digit_val(int c)
{
    if (c >= '0' && c <= '9')
        return c - '0';
    c |= 32;
    if (c >= 'a' && c <= 'z')
        return c - 'a' + 10;
    return 99;
}

/* İşaretsiz değeri ve taşmayı hesaplar; `neg` işareti döner. */
static unsigned long long parse_ull(const char *s, char **end, int base, int *neg, int *overflow)
{
    const char *p = s;
    *neg = 0;
    *overflow = 0;
    if (base < 0 || base == 1 || base > 36) {
        errno = EINVAL;
        if (end)
            *end = (char *)s;
        return 0;
    }
    while (isspace((unsigned char)*p))
        p++;
    if (*p == '+' || *p == '-')
        *neg = *p++ == '-';
    if ((base == 0 || base == 16) && p[0] == '0' && (p[1] | 32) == 'x' && digit_val((unsigned char)p[2]) < 16) {
        p += 2;
        base = 16;
    } else if (base == 0) {
        base = p[0] == '0' ? 8 : 10;
    }
    const char *start = p;
    unsigned long long v = 0;
    for (; digit_val((unsigned char)*p) < base; p++) {
        unsigned d = (unsigned)digit_val((unsigned char)*p);
        if (v > (ULLONG_MAX - d) / (unsigned)base)
            *overflow = 1;
        else
            v = v * (unsigned)base + d;
    }
    if (end)
        *end = (char *)(p == start ? s : p);
    return v;
}

long long strtoll(const char *restrict s, char **restrict end, int base)
{
    int neg, of;
    unsigned long long v = parse_ull(s, end, base, &neg, &of);
    if (of || (!neg && v > (unsigned long long)LLONG_MAX) || (neg && v > (unsigned long long)LLONG_MAX + 1)) {
        errno = ERANGE;
        return neg ? LLONG_MIN : LLONG_MAX;
    }
    return neg ? (long long)(0 - v) : (long long)v;
}

long strtol(const char *restrict s, char **restrict end, int base)
{
    return strtoll(s, end, base);
}

unsigned long long strtoull(const char *restrict s, char **restrict end, int base)
{
    int neg, of;
    unsigned long long v = parse_ull(s, end, base, &neg, &of);
    if (of) {
        errno = ERANGE;
        return ULLONG_MAX;
    }
    return neg ? 0 - v : v;
}

unsigned long strtoul(const char *restrict s, char **restrict end, int base)
{
    return strtoull(s, end, base);
}

intmax_t strtoimax(const char *restrict s, char **restrict end, int base)
{
    return strtoll(s, end, base);
}

uintmax_t strtoumax(const char *restrict s, char **restrict end, int base)
{
    return strtoull(s, end, base);
}

int atoi(const char *s) { return (int)strtol(s, NULL, 10); }
long atol(const char *s) { return strtol(s, NULL, 10); }
long long atoll(const char *s) { return strtoll(s, NULL, 10); }

long double strtold(const char *restrict s, char **restrict end)
{
    return strtod(s, end);
}

int abs(int v) { return v < 0 ? -v : v; }
long labs(long v) { return v < 0 ? -v : v; }
long long llabs(long long v) { return v < 0 ? -v : v; }
intmax_t imaxabs(intmax_t v) { return v < 0 ? -v : v; }
div_t div(int a, int b) { return (div_t){a / b, a % b}; }
ldiv_t ldiv(long a, long b) { return (ldiv_t){a / b, a % b}; }
lldiv_t lldiv(long long a, long long b) { return (lldiv_t){a / b, a % b}; }

/* ───────────────────────── Sıralama ve arama ───────────────────────── */

static void swap_bytes(char *a, char *b, size_t n)
{
    while (n--) {
        char t = *a;
        *a++ = *b;
        *b++ = t;
    }
}

typedef int (*cmp_r_t)(const void *, const void *, void *);

/* Introsort benzeri: üçün ortancası pivotlu hızlı sıralama, küçük
 * parçalarda araya ekleme sıralaması. */
static void sort_r(char *base, size_t n, size_t size, cmp_r_t cmp, void *arg)
{
    while (n > 12) {
        char *lo = base, *hi = base + (n - 1) * size, *mid = base + (n / 2) * size;
        if (cmp(mid, lo, arg) < 0)
            swap_bytes(mid, lo, size);
        if (cmp(hi, mid, arg) < 0) {
            swap_bytes(hi, mid, size);
            if (cmp(mid, lo, arg) < 0)
                swap_bytes(mid, lo, size);
        }
        /* Pivotu sona yakına taşı */
        swap_bytes(mid, hi - size, size);
        char *pivot = hi - size;
        char *i = lo, *j = pivot;
        for (;;) {
            do
                i += size;
            while (cmp(i, pivot, arg) < 0);
            do
                j -= size;
            while (j > lo && cmp(pivot, j, arg) < 0);
            if (i >= j)
                break;
            swap_bytes(i, j, size);
        }
        swap_bytes(i, pivot, size);
        size_t left = (size_t)(i - base) / size;
        size_t right = n - left - 1;
        /* Küçük tarafı özyinele, büyük tarafı döngüyle */
        if (left < right) {
            sort_r(base, left, size, cmp, arg);
            base = i + size;
            n = right;
        } else {
            sort_r(i + size, right, size, cmp, arg);
            n = left;
        }
    }
    for (size_t k = 1; k < n; k++)
        for (char *p = base + k * size; p > base && cmp(p - size, p, arg) > 0; p -= size)
            swap_bytes(p, p - size, size);
}

static int call_cmp(const void *a, const void *b, void *arg)
{
    return ((int (*)(const void *, const void *))arg)(a, b);
}

void qsort(void *base, size_t n, size_t size, int (*cmp)(const void *, const void *))
{
    if (n > 1 && size)
        sort_r(base, n, size, call_cmp, (void *)cmp);
}

void qsort_r(void *base, size_t n, size_t size, int (*cmp)(const void *, const void *, void *), void *arg)
{
    if (n > 1 && size)
        sort_r(base, n, size, cmp, arg);
}

void *bsearch(const void *key, const void *base, size_t n, size_t size, int (*cmp)(const void *, const void *))
{
    const char *b = base;
    while (n) {
        const char *mid = b + (n / 2) * size;
        int c = cmp(key, mid);
        if (c == 0)
            return (void *)mid;
        if (c > 0) {
            b = mid + size;
            n -= n / 2 + 1;
        } else {
            n /= 2;
        }
    }
    return NULL;
}

/* ───────────────────────── Rastgele sayılar ───────────────────────── */

static uint64_t rand_state = 1;

void srand(unsigned seed)
{
    rand_state = seed;
}

int rand(void)
{
    rand_state = rand_state * 6364136223846793005ULL + 1;
    return (int)(rand_state >> 33);
}

int rand_r(unsigned *seed)
{
    unsigned x = *seed;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *seed = x;
    return (int)(x & RAND_MAX);
}

long random(void) { return rand(); }
void srandom(unsigned seed) { srand(seed); }

static uint64_t drand_state = 0x1234ABCD330EULL;

void srand48(long seed)
{
    drand_state = ((uint64_t)(uint32_t)seed << 16) | 0x330E;
}

static uint64_t next48(void)
{
    drand_state = (drand_state * 0x5DEECE66DULL + 0xB) & ((1ULL << 48) - 1);
    return drand_state;
}

double drand48(void) { return (double)next48() / (double)(1ULL << 48); }
long lrand48(void) { return (long)(next48() >> 17); }

void arc4random_buf(void *buf, size_t n)
{
    unsigned char *p = buf;
    while (n) {
        size_t k = n > 256 ? 256 : n;
        if (getentropy(p, k) != 0) {
            /* Olmamalı: zayıf yedek */
            for (size_t i = 0; i < k; i++)
                p[i] = (unsigned char)(rand() >> 7);
        }
        p += k;
        n -= k;
    }
}

unsigned arc4random(void)
{
    unsigned v;
    arc4random_buf(&v, sizeof v);
    return v;
}

unsigned arc4random_uniform(unsigned bound)
{
    if (bound < 2)
        return 0;
    unsigned min = -bound % bound;
    for (;;) {
        unsigned r = arc4random();
        if (r >= min)
            return r % bound;
    }
}

/* ───────────────────────── Çok baytlı karakterler (UTF-8) ───────────────────────── */

size_t mbrtowc(wchar_t *restrict pwc, const char *restrict s, size_t n, mbstate_t *restrict ps)
{
    (void)ps;
    if (!s)
        return 0;
    if (!n)
        return (size_t)-2;
    const unsigned char *p = (const unsigned char *)s;
    unsigned c = p[0];
    size_t len;
    if (c < 0x80) {
        len = 1;
    } else if (c >= 0xc2 && c < 0xe0) {
        len = 2;
        c &= 0x1f;
    } else if (c >= 0xe0 && c < 0xf0) {
        len = 3;
        c &= 0x0f;
    } else if (c >= 0xf0 && c < 0xf5) {
        len = 4;
        c &= 0x07;
    } else {
        errno = EILSEQ;
        return (size_t)-1;
    }
    if (n < len)
        return (size_t)-2;
    for (size_t i = 1; i < len; i++) {
        if ((p[i] & 0xc0) != 0x80) {
            errno = EILSEQ;
            return (size_t)-1;
        }
        c = c << 6 | (p[i] & 0x3f);
    }
    if (pwc)
        *pwc = (wchar_t)c;
    return c ? len : 0;
}

size_t wcrtomb(char *restrict s, wchar_t wc, mbstate_t *restrict ps)
{
    (void)ps;
    unsigned c = (unsigned)wc;
    if (!s)
        return 1;
    if (c < 0x80) {
        s[0] = (char)c;
        return 1;
    }
    if (c < 0x800) {
        s[0] = (char)(0xc0 | c >> 6);
        s[1] = (char)(0x80 | (c & 0x3f));
        return 2;
    }
    if (c < 0x10000) {
        if (c >= 0xd800 && c < 0xe000) {
            errno = EILSEQ;
            return (size_t)-1;
        }
        s[0] = (char)(0xe0 | c >> 12);
        s[1] = (char)(0x80 | ((c >> 6) & 0x3f));
        s[2] = (char)(0x80 | (c & 0x3f));
        return 3;
    }
    if (c < 0x110000) {
        s[0] = (char)(0xf0 | c >> 18);
        s[1] = (char)(0x80 | ((c >> 12) & 0x3f));
        s[2] = (char)(0x80 | ((c >> 6) & 0x3f));
        s[3] = (char)(0x80 | (c & 0x3f));
        return 4;
    }
    errno = EILSEQ;
    return (size_t)-1;
}

int mbsinit(const mbstate_t *ps)
{
    (void)ps;
    return 1;
}

int mblen(const char *s, size_t n)
{
    return mbtowc(NULL, s, n);
}

int mbtowc(wchar_t *restrict pwc, const char *restrict s, size_t n)
{
    if (!s)
        return 0;
    size_t r = mbrtowc(pwc, s, n, NULL);
    return r >= (size_t)-2 ? -1 : (int)r;
}

int wctomb(char *s, wchar_t wc)
{
    if (!s)
        return 0;
    size_t r = wcrtomb(s, wc, NULL);
    return r == (size_t)-1 ? -1 : (int)r;
}

size_t mbstowcs(wchar_t *restrict dst, const char *restrict src, size_t n)
{
    size_t count = 0;
    while (!dst || count < n) {
        wchar_t wc;
        size_t r = mbrtowc(&wc, src, 4, NULL);
        if (r == (size_t)-1 || r == (size_t)-2)
            return (size_t)-1;
        if (r == 0) {
            if (dst)
                dst[count] = 0;
            return count;
        }
        if (dst)
            dst[count] = wc;
        count++;
        src += r;
    }
    return count;
}

size_t wcstombs(char *restrict dst, const wchar_t *restrict src, size_t n)
{
    size_t count = 0;
    char buf[4];
    for (;; src++) {
        if (!*src) {
            if (dst && count < n)
                dst[count] = 0;
            return count;
        }
        size_t r = wcrtomb(buf, *src, NULL);
        if (r == (size_t)-1)
            return (size_t)-1;
        if (dst) {
            if (count + r > n)
                return count;
            memcpy(dst + count, buf, r);
        }
        count += r;
    }
}

size_t wcslen(const wchar_t *s)
{
    const wchar_t *p = s;
    while (*p)
        p++;
    return (size_t)(p - s);
}

int wcscmp(const wchar_t *a, const wchar_t *b)
{
    while (*a && *a == *b)
        a++, b++;
    return *a < *b ? -1 : *a > *b;
}

wchar_t *wcscpy(wchar_t *restrict d, const wchar_t *restrict s)
{
    wchar_t *r = d;
    while ((*d++ = *s++))
        ;
    return r;
}

int wcwidth(wchar_t wc)
{
    if (wc == 0)
        return 0;
    if (wc < 32 || (wc >= 0x7f && wc < 0xa0))
        return -1;
    if ((wc >= 0x1100 && wc <= 0x115f) || (wc >= 0x2e80 && wc <= 0xa4cf) || (wc >= 0xac00 && wc <= 0xd7a3) ||
        (wc >= 0xf900 && wc <= 0xfaff) || (wc >= 0xff00 && wc <= 0xff60) || (wc >= 0x1f300 && wc <= 0x1faff))
        return 2;
    if (wc >= 0x300 && wc <= 0x36f)
        return 0;
    return 1;
}
