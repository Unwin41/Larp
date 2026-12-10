/* errno, yerel ayar, getopt, değişken argümanlı POSIX sarmalayıcıları,
 * posix_spawn yardımcıları, dlfcn ve long double matematik. */
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <locale.h>
#include <math.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

static int errno_value;

int *__errno_location(void)
{
    return &errno_value;
}

/* ───────────────────────── Yerel ayar ───────────────────────── */

char *setlocale(int category, const char *locale)
{
    (void)category;
    /* Yalnızca "C"/"POSIX" ve "" (varsayılan = C.UTF-8) */
    if (!locale || !*locale || !strcmp(locale, "C") || !strcmp(locale, "POSIX") || strstr(locale, "UTF-8") ||
        strstr(locale, "utf8"))
        return "C";
    return NULL;
}

struct lconv *localeconv(void)
{
    static struct lconv lc = {
        ".", "", "", "", "", "", "", "", "", "",
        CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX,
        CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX, CHAR_MAX,
    };
    return &lc;
}

/* ───────────────────────── getopt ───────────────────────── */

char *optarg;
int optind = 1, opterr = 1, optopt;
static int optpos = 1;

int getopt(int argc, char *const argv[], const char *opts)
{
    if (optind == 0) {
        optind = 1;
        optpos = 1;
    }
    if (optind >= argc || !argv[optind] || argv[optind][0] != '-' || !argv[optind][1])
        return -1;
    if (!strcmp(argv[optind], "--")) {
        optind++;
        return -1;
    }
    int c = (unsigned char)argv[optind][optpos];
    const char *spec = strchr(opts + (*opts == ':' || *opts == '+'), c);
    int quiet = *opts == ':' || (*opts == '+' && opts[1] == ':');
    if (!spec || c == ':') {
        optopt = c;
        if (opterr && !quiet)
            fprintf(stderr, "%s: geçersiz seçenek -- '%c'\n", argv[0], c);
        if (!argv[optind][++optpos]) {
            optind++;
            optpos = 1;
        }
        return '?';
    }
    if (spec[1] == ':') {
        if (argv[optind][optpos + 1]) {
            optarg = argv[optind] + optpos + 1;
        } else if (spec[2] == ':') {
            optarg = NULL;
        } else if (optind + 1 < argc) {
            optarg = argv[++optind];
        } else {
            optopt = c;
            optind++;
            optpos = 1;
            if (quiet)
                return ':';
            if (opterr)
                fprintf(stderr, "%s: seçenek bir argüman gerektirir -- '%c'\n", argv[0], c);
            return '?';
        }
        optind++;
        optpos = 1;
        return c;
    }
    if (!argv[optind][++optpos]) {
        optind++;
        optpos = 1;
    }
    return c;
}

/* ───────────────────────── Değişken argümanlı sarmalayıcılar ───────────────────────── */

extern int __larp_open(const char *path, int flags, unsigned mode);
extern int __larp_fcntl(int fd, int cmd, long arg);
extern int __larp_winsize(int fd, struct winsize *ws);

int open(const char *path, int flags, ...)
{
    unsigned mode = 0;
    if (flags & O_CREAT) {
        va_list ap;
        va_start(ap, flags);
        mode = va_arg(ap, unsigned);
        va_end(ap);
    }
    return __larp_open(path, flags, mode);
}

int creat(const char *path, mode_t mode)
{
    return __larp_open(path, O_WRONLY | O_CREAT | O_TRUNC, mode);
}

int fcntl(int fd, int cmd, ...)
{
    va_list ap;
    va_start(ap, cmd);
    long arg = va_arg(ap, long);
    va_end(ap);
    return __larp_fcntl(fd, cmd, arg);
}

int ioctl(int fd, unsigned long req, ...)
{
    va_list ap;
    va_start(ap, req);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    if (req == TIOCGWINSZ)
        return __larp_winsize(fd, arg);
    errno = ENOTTY;
    return -1;
}

static char **collect_args(const char *arg0, va_list ap)
{
    va_list c;
    va_copy(c, ap);
    int n = 1;
    while (va_arg(c, char *))
        n++;
    va_end(c);
    char **argv = malloc(sizeof(char *) * (size_t)(n + 1));
    if (!argv)
        return NULL;
    argv[0] = (char *)arg0;
    for (int i = 1; i < n; i++)
        argv[i] = va_arg(ap, char *);
    argv[n] = NULL;
    return argv;
}

int execl(const char *path, const char *arg, ...)
{
    va_list ap;
    va_start(ap, arg);
    char **argv = collect_args(arg, ap);
    va_end(ap);
    if (!argv)
        return -1;
    execv(path, argv);
    free(argv);
    return -1;
}

int execlp(const char *file, const char *arg, ...)
{
    va_list ap;
    va_start(ap, arg);
    char **argv = collect_args(arg, ap);
    va_end(ap);
    if (!argv)
        return -1;
    execvp(file, argv);
    free(argv);
    return -1;
}

/* ───────────────────────── posix_spawn yardımcıları ───────────────────────── */

struct __spawn_action {
    int kind;
    int fd;
    int newfd;
    int flags;
    unsigned mode;
    char *path;
};

int posix_spawn_file_actions_init(posix_spawn_file_actions_t *fa)
{
    fa->__count = fa->__cap = 0;
    fa->__actions = NULL;
    return 0;
}

int posix_spawn_file_actions_destroy(posix_spawn_file_actions_t *fa)
{
    for (int i = 0; i < fa->__count; i++)
        free(fa->__actions[i].path);
    free(fa->__actions);
    fa->__actions = NULL;
    fa->__count = fa->__cap = 0;
    return 0;
}

static struct __spawn_action *add_action(posix_spawn_file_actions_t *fa)
{
    if (fa->__count == fa->__cap) {
        int nc = fa->__cap ? fa->__cap * 2 : 4;
        struct __spawn_action *a = realloc(fa->__actions, sizeof *a * (size_t)nc);
        if (!a)
            return NULL;
        fa->__actions = a;
        fa->__cap = nc;
    }
    struct __spawn_action *a = &fa->__actions[fa->__count++];
    memset(a, 0, sizeof *a);
    return a;
}

int posix_spawn_file_actions_adddup2(posix_spawn_file_actions_t *fa, int fd, int newfd)
{
    struct __spawn_action *a = add_action(fa);
    if (!a)
        return ENOMEM;
    a->kind = 1;
    a->fd = fd;
    a->newfd = newfd;
    return 0;
}

int posix_spawn_file_actions_addclose(posix_spawn_file_actions_t *fa, int fd)
{
    struct __spawn_action *a = add_action(fa);
    if (!a)
        return ENOMEM;
    a->kind = 2;
    a->fd = fd;
    return 0;
}

int posix_spawn_file_actions_addopen(posix_spawn_file_actions_t *restrict fa, int fd, const char *restrict path,
                                     int flags, mode_t mode)
{
    char *p = strdup(path);
    if (!p)
        return ENOMEM;
    struct __spawn_action *a = add_action(fa);
    if (!a) {
        free(p);
        return ENOMEM;
    }
    a->kind = 3;
    a->fd = fd;
    a->flags = flags;
    a->mode = mode;
    a->path = p;
    return 0;
}

int posix_spawnattr_init(posix_spawnattr_t *a)
{
    a->__flags = 0;
    a->__pgroup = 0;
    return 0;
}

int posix_spawnattr_destroy(posix_spawnattr_t *a)
{
    (void)a;
    return 0;
}

int posix_spawnattr_setpgroup(posix_spawnattr_t *a, pid_t pgroup)
{
    a->__pgroup = pgroup;
    return 0;
}

/* ───────────────────────── Sinyal kümeleri ───────────────────────── */

#include <signal.h>

int sigemptyset(sigset_t *s) { *s = 0; return 0; }
int sigfillset(sigset_t *s) { *s = ~0UL; return 0; }

int sigaddset(sigset_t *s, int sig)
{
    if (sig <= 0 || sig >= NSIG) {
        errno = EINVAL;
        return -1;
    }
    *s |= 1UL << (sig - 1);
    return 0;
}

int sigdelset(sigset_t *s, int sig)
{
    if (sig <= 0 || sig >= NSIG) {
        errno = EINVAL;
        return -1;
    }
    *s &= ~(1UL << (sig - 1));
    return 0;
}

int sigismember(const sigset_t *s, int sig)
{
    if (sig <= 0 || sig >= NSIG) {
        errno = EINVAL;
        return -1;
    }
    return !!(*s & (1UL << (sig - 1)));
}

void psignal(int sig, const char *msg)
{
    if (msg && *msg)
        fprintf(stderr, "%s: %s\n", msg, strsignal(sig));
    else
        fprintf(stderr, "%s\n", strsignal(sig));
}

/* ───────────────────────── dlfcn ───────────────────────── */

static const char *dl_error = "Larp'ta dinamik bağlama yok";

void *dlopen(const char *path, int flags)
{
    (void)path;
    (void)flags;
    return NULL;
}

void *dlsym(void *restrict h, const char *restrict name)
{
    (void)h;
    (void)name;
    return NULL;
}

int dlclose(void *h)
{
    (void)h;
    return 0;
}

char *dlerror(void)
{
    const char *e = dl_error;
    return (char *)e;
}

imaxdiv_t imaxdiv(intmax_t a, intmax_t b)
{
    return (imaxdiv_t){a / b, a % b};
}

/* ───────────────────────── long double matematik (double üzerinden) ───────────────────────── */

#define L1(f) \
    long double f##l(long double x) { return f((double)x); }
#define L2(f) \
    long double f##l(long double x, long double y) { return f((double)x, (double)y); }

L1(acos) L1(asin) L1(atan) L1(cos) L1(sin) L1(tan) L1(acosh) L1(asinh) L1(atanh) L1(cosh) L1(sinh) L1(tanh)
L1(exp) L1(exp2) L1(expm1) L1(log) L1(log10) L1(log1p) L1(log2) L1(logb) L1(cbrt) L1(sqrt) L1(fabs) L1(ceil)
L1(floor) L1(round) L1(trunc) L1(rint) L1(nearbyint) L1(erf) L1(erfc) L1(tgamma) L1(lgamma)
L2(atan2) L2(pow) L2(fmod) L2(remainder) L2(hypot) L2(copysign) L2(fdim) L2(fmax) L2(fmin) L2(nextafter)

long double fmal(long double x, long double y, long double z) { return fma((double)x, (double)y, (double)z); }
long double frexpl(long double x, int *e) { return frexp((double)x, e); }
long double ldexpl(long double x, int e) { return ldexp((double)x, e); }
long double scalbnl(long double x, int e) { return scalbn((double)x, e); }
long double nanl(const char *s) { return nan(s); }

long double modfl(long double x, long double *ip)
{
    double i;
    double f = modf((double)x, &i);
    *ip = i;
    return f;
}

double nexttoward(double x, long double y)
{
    return nextafter(x, (double)y);
}
