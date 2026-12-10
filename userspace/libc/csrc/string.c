/* string.h ve strings.h (memcpy, memmove, memset, memcmp, bcmp ve strlen
 * Rust compiler_builtins'ten gelir). */
#include <ctype.h>
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

void *memchr(const void *s, int c, size_t n)
{
    const unsigned char *p = s;
    for (; n; n--, p++)
        if (*p == (unsigned char)c)
            return (void *)p;
    return NULL;
}

void *memrchr(const void *s, int c, size_t n)
{
    const unsigned char *p = (const unsigned char *)s + n;
    while (n--)
        if (*--p == (unsigned char)c)
            return (void *)p;
    return NULL;
}

void *memmem(const void *hay, size_t hn, const void *needle, size_t nn)
{
    const unsigned char *h = hay, *n = needle;
    if (nn == 0)
        return (void *)hay;
    while (hn >= nn) {
        const unsigned char *p = memchr(h, n[0], hn - nn + 1);
        if (!p)
            return NULL;
        if (memcmp(p, n, nn) == 0)
            return (void *)p;
        hn -= (size_t)(p - h) + 1;
        h = p + 1;
    }
    return NULL;
}

void *mempcpy(void *restrict dst, const void *restrict src, size_t n)
{
    return (char *)memcpy(dst, src, n) + n;
}

void *memccpy(void *restrict dst, const void *restrict src, int c, size_t n)
{
    unsigned char *d = dst;
    const unsigned char *s = src;
    for (; n; n--) {
        if ((*d++ = *s++) == (unsigned char)c)
            return d;
    }
    return NULL;
}

size_t strnlen(const char *s, size_t n)
{
    const char *p = memchr(s, 0, n);
    return p ? (size_t)(p - s) : n;
}

char *strcpy(char *restrict d, const char *restrict s)
{
    char *r = d;
    while ((*d++ = *s++))
        ;
    return r;
}

char *stpcpy(char *restrict d, const char *restrict s)
{
    while ((*d = *s++))
        d++;
    return d;
}

char *strncpy(char *restrict d, const char *restrict s, size_t n)
{
    char *r = d;
    for (; n && *s; n--)
        *d++ = *s++;
    for (; n; n--)
        *d++ = 0;
    return r;
}

char *stpncpy(char *restrict d, const char *restrict s, size_t n)
{
    for (; n && *s; n--)
        *d++ = *s++;
    char *end = d;
    for (; n; n--)
        *d++ = 0;
    return end;
}

size_t strlcpy(char *restrict d, const char *restrict s, size_t n)
{
    size_t len = strlen(s);
    if (n) {
        size_t c = len < n - 1 ? len : n - 1;
        memcpy(d, s, c);
        d[c] = 0;
    }
    return len;
}

size_t strlcat(char *restrict d, const char *restrict s, size_t n)
{
    size_t dl = strnlen(d, n);
    if (dl == n)
        return n + strlen(s);
    return dl + strlcpy(d + dl, s, n - dl);
}

char *strcat(char *restrict d, const char *restrict s)
{
    strcpy(d + strlen(d), s);
    return d;
}

char *strncat(char *restrict d, const char *restrict s, size_t n)
{
    char *p = d + strlen(d);
    for (; n && *s; n--)
        *p++ = *s++;
    *p = 0;
    return d;
}

int strcmp(const char *a, const char *b)
{
    const unsigned char *x = (const unsigned char *)a, *y = (const unsigned char *)b;
    while (*x && *x == *y)
        x++, y++;
    return *x - *y;
}

int strncmp(const char *a, const char *b, size_t n)
{
    const unsigned char *x = (const unsigned char *)a, *y = (const unsigned char *)b;
    if (!n)
        return 0;
    while (--n && *x && *x == *y)
        x++, y++;
    return *x - *y;
}

int strcoll(const char *a, const char *b)
{
    return strcmp(a, b);
}

size_t strxfrm(char *restrict d, const char *restrict s, size_t n)
{
    size_t len = strlen(s);
    if (len < n)
        strcpy(d, s);
    return len;
}

int strcasecmp(const char *a, const char *b)
{
    const unsigned char *x = (const unsigned char *)a, *y = (const unsigned char *)b;
    while (*x && tolower(*x) == tolower(*y))
        x++, y++;
    return tolower(*x) - tolower(*y);
}

int strncasecmp(const char *a, const char *b, size_t n)
{
    const unsigned char *x = (const unsigned char *)a, *y = (const unsigned char *)b;
    if (!n)
        return 0;
    while (--n && *x && tolower(*x) == tolower(*y))
        x++, y++;
    return tolower(*x) - tolower(*y);
}

char *strchr(const char *s, int c)
{
    char *p = strchrnul(s, c);
    return *(unsigned char *)p == (unsigned char)c ? p : NULL;
}

char *strchrnul(const char *s, int c)
{
    while (*s && *(unsigned char *)s != (unsigned char)c)
        s++;
    return (char *)s;
}

char *strrchr(const char *s, int c)
{
    return memrchr(s, c, strlen(s) + 1);
}

char *index(const char *s, int c)
{
    return strchr(s, c);
}

char *rindex(const char *s, int c)
{
    return strrchr(s, c);
}

size_t strspn(const char *s, const char *accept)
{
    unsigned char set[32] = {0};
    const unsigned char *a = (const unsigned char *)accept;
    for (; *a; a++)
        set[*a >> 3] |= 1 << (*a & 7);
    const unsigned char *p = (const unsigned char *)s;
    while (*p && (set[*p >> 3] & (1 << (*p & 7))))
        p++;
    return (size_t)(p - (const unsigned char *)s);
}

size_t strcspn(const char *s, const char *reject)
{
    unsigned char set[32] = {0};
    const unsigned char *a = (const unsigned char *)reject;
    for (; *a; a++)
        set[*a >> 3] |= 1 << (*a & 7);
    const unsigned char *p = (const unsigned char *)s;
    while (*p && !(set[*p >> 3] & (1 << (*p & 7))))
        p++;
    return (size_t)(p - (const unsigned char *)s);
}

char *strpbrk(const char *s, const char *accept)
{
    s += strcspn(s, accept);
    return *s ? (char *)s : NULL;
}

char *strstr(const char *hay, const char *needle)
{
    return memmem(hay, strlen(hay), needle, strlen(needle));
}

char *strcasestr(const char *hay, const char *needle)
{
    size_t n = strlen(needle);
    for (; *hay; hay++)
        if (strncasecmp(hay, needle, n) == 0)
            return (char *)hay;
    return n ? NULL : (char *)hay;
}

char *strtok_r(char *restrict s, const char *restrict delim, char **restrict save)
{
    if (!s && !(s = *save))
        return NULL;
    s += strspn(s, delim);
    if (!*s)
        return *save = NULL;
    char *end = s + strcspn(s, delim);
    if (*end)
        *end++ = 0;
    else
        end = NULL;
    *save = end;
    return s;
}

char *strtok(char *restrict s, const char *restrict delim)
{
    static char *save;
    return strtok_r(s, delim, &save);
}

char *strsep(char **sp, const char *delim)
{
    char *s = *sp;
    if (!s)
        return NULL;
    char *end = s + strcspn(s, delim);
    if (*end)
        *end++ = 0;
    else
        end = NULL;
    *sp = end;
    return s;
}

char *strdup(const char *s)
{
    size_t n = strlen(s) + 1;
    char *d = malloc(n);
    return d ? memcpy(d, s, n) : NULL;
}

char *strndup(const char *s, size_t n)
{
    n = strnlen(s, n);
    char *d = malloc(n + 1);
    if (!d)
        return NULL;
    memcpy(d, s, n);
    d[n] = 0;
    return d;
}

void bcopy(const void *src, void *dst, size_t n)
{
    memmove(dst, src, n);
}

void bzero(void *s, size_t n)
{
    memset(s, 0, n);
}

void explicit_bzero(void *s, size_t n)
{
    volatile unsigned char *p = s;
    while (n--)
        *p++ = 0;
}

int ffs(int v)
{
    if (!v)
        return 0;
    int i = 1;
    while (!(v & 1))
        v = (int)((unsigned)v >> 1), i++;
    return i;
}

/* ───────────────────────── Hata metinleri ───────────────────────── */

static const struct {
    int code;
    const char *text;
} errors[] = {
    {0, "Başarılı"},
    {EPERM, "İşlem izni yok"},
    {ENOENT, "Böyle bir dosya ya da dizin yok"},
    {ESRCH, "Böyle bir süreç yok"},
    {EINTR, "Sistem çağrısı kesildi"},
    {EIO, "Giriş/çıkış hatası"},
    {ENXIO, "Böyle bir aygıt ya da adres yok"},
    {E2BIG, "Argüman listesi çok uzun"},
    {ENOEXEC, "Çalıştırılabilir dosya biçimi hatalı"},
    {EBADF, "Geçersiz dosya tanımlayıcısı"},
    {ECHILD, "Alt süreç yok"},
    {EAGAIN, "Kaynak geçici olarak kullanılamıyor"},
    {ENOMEM, "Bellek yetersiz"},
    {EACCES, "Erişim reddedildi"},
    {EFAULT, "Geçersiz adres"},
    {EBUSY, "Aygıt ya da kaynak meşgul"},
    {EEXIST, "Dosya zaten var"},
    {EXDEV, "Aygıtlar arası bağlantı"},
    {ENODEV, "Böyle bir aygıt yok"},
    {ENOTDIR, "Bir dizin değil"},
    {EISDIR, "Bir dizin"},
    {EINVAL, "Geçersiz argüman"},
    {ENFILE, "Sistemde çok fazla açık dosya var"},
    {EMFILE, "Çok fazla açık dosya"},
    {ENOTTY, "Terminal değil"},
    {EFBIG, "Dosya çok büyük"},
    {ENOSPC, "Aygıtta yer kalmadı"},
    {ESPIPE, "Geçersiz konumlama"},
    {EROFS, "Salt okunur dosya sistemi"},
    {EMLINK, "Çok fazla bağlantı"},
    {EPIPE, "Kırık boru"},
    {EDOM, "Sayısal argüman tanım kümesi dışında"},
    {ERANGE, "Sayısal sonuç aralık dışında"},
    {EDEADLK, "Kaynak kilitlenmesi önlendi"},
    {ENAMETOOLONG, "Dosya adı çok uzun"},
    {ENOLCK, "Kilit yok"},
    {ENOSYS, "İşlev desteklenmiyor"},
    {ENOTEMPTY, "Dizin boş değil"},
    {ELOOP, "Çok fazla sembolik bağlantı"},
    {EOVERFLOW, "Değer veri türü için çok büyük"},
    {EILSEQ, "Geçersiz bayt dizisi"},
    {ENOTSOCK, "Bir soket değil"},
    {EMSGSIZE, "İleti çok uzun"},
    {EPROTONOSUPPORT, "Protokol desteklenmiyor"},
    {ENOTSUP, "Desteklenmiyor"},
    {EAFNOSUPPORT, "Adres ailesi desteklenmiyor"},
    {EADDRINUSE, "Adres kullanımda"},
    {ENETUNREACH, "Ağa ulaşılamıyor"},
    {ECONNRESET, "Bağlantı karşı taraftan sıfırlandı"},
    {ENOTCONN, "Bağlı değil"},
    {ETIMEDOUT, "Bağlantı zaman aşımına uğradı"},
    {ECONNREFUSED, "Bağlantı reddedildi"},
    {EHOSTUNREACH, "Bilgisayara ulaşılamıyor"},
    {EALREADY, "İşlem zaten sürüyor"},
    {EINPROGRESS, "İşlem sürüyor"},
};

char *strerror(int err)
{
    static char unknown[32];
    for (size_t i = 0; i < sizeof errors / sizeof errors[0]; i++)
        if (errors[i].code == err)
            return (char *)errors[i].text;
    char *p = unknown + sizeof unknown - 1;
    unsigned v = err < 0 ? -(unsigned)err : (unsigned)err;
    *p = 0;
    do
        *--p = (char)('0' + v % 10);
    while (v /= 10);
    if (err < 0)
        *--p = '-';
    static const char prefix[] = "Bilinmeyen hata ";
    p -= sizeof prefix - 1;
    memcpy(p, prefix, sizeof prefix - 1);
    return p;
}

int strerror_r(int err, char *buf, size_t n)
{
    const char *s = strerror(err);
    if (strlen(s) >= n)
        return ERANGE;
    strcpy(buf, s);
    return 0;
}

char *strsignal(int sig)
{
    static const char *names[32] = {
        "Bilinmeyen sinyal", "Kapatma (SIGHUP)", "Kesme (SIGINT)", "Çıkış (SIGQUIT)",
        "Geçersiz komut (SIGILL)", "İzleme tuzağı (SIGTRAP)", "Durduruldu (SIGABRT)", "Veriyolu hatası (SIGBUS)",
        "Kayan nokta hatası (SIGFPE)", "Öldürüldü (SIGKILL)", "Kullanıcı sinyali 1 (SIGUSR1)",
        "Bellek hatası (SIGSEGV)", "Kullanıcı sinyali 2 (SIGUSR2)", "Kırık boru (SIGPIPE)", "Alarm (SIGALRM)",
        "Sonlandırıldı (SIGTERM)", "Sinyal 16", "Alt süreç bitti (SIGCHLD)", "Devam (SIGCONT)",
        "Durduruldu (SIGSTOP)", "Durduruldu (SIGTSTP)", "Terminal girişi (SIGTTIN)", "Terminal çıkışı (SIGTTOU)",
        "Acil veri (SIGURG)", "Sinyal 24", "Sinyal 25", "Sinyal 26", "Sinyal 27",
        "Pencere boyutu (SIGWINCH)", "Sinyal 29", "Sinyal 30", "Hatalı sistem çağrısı (SIGSYS)",
    };
    return (char *)(sig > 0 && sig < 32 ? names[sig] : names[0]);
}
