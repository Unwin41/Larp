/* Larp C kütüphanesi testi: her işlev grubunu gerçek davranışa karşı
 * denetler. Çıktı systest ile aynı biçimdedir. */
#include <assert.h>
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <locale.h>
#include <math.h>
#include <setjmp.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int passed, failed;

static void check(const char *name, int ok)
{
    if (ok) {
        printf("  [ OK ] %s\n", name);
        passed++;
    } else {
        printf("  \x1b[31m[HATA]\x1b[0m %s\n", name);
        failed++;
    }
}

static int fmt_is(const char *expect, const char *fmt, ...)
{
    char buf[256];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    if (strcmp(buf, expect) != 0) {
        printf("    \"%s\" → \"%s\" (beklenen \"%s\")\n", fmt, buf, expect);
        return 0;
    }
    return 1;
}

static void test_printf(void)
{
    puts("printf:");
    check("tamsayılar", fmt_is("42 -7 +3  5 0x1f 0X1F 017 4294967295", "%d %i %+d % d %#x %#X %#o %u", 42, -7, 3, 5, 31,
                                31, 15, UINT_MAX));
    check("genişlik ve hizalama", fmt_is("[   12][12   ][00012][-0012]", "[%5d][%-5d][%05d][%05d]", 12, 12, 12, -12));
    check("duyarlık", fmt_is("[  007][ab][hel]", "[%5.3d][%.2s][%.*s]", 7, "abc", 3, "hello"));
    check("uzunluklar", fmt_is("-128 65535 9223372036854775807 18446744073709551615", "%hhd %hu %lld %llu",
                                (signed char)-128, 65535, LLONG_MAX, ULLONG_MAX));
    check("%zu %jd %td", fmt_is("8 -1 3", "%zu %jd %td", sizeof(long), (intmax_t)-1, (ptrdiff_t)3));
    check("%f", fmt_is("3.141593 -0.50 1e+10", "%f %.2f %.0e", M_PI, -0.5, 1e10));
    check("%e", fmt_is("1.234568e+05 1.0E-07", "%e %.1E", 123456.789, 1e-7));
    check("%g", fmt_is("0.0001 1e-05 123457 1.5 100000 1e+06", "%g %g %g %g %g %g", 0.0001, 0.00001, 123456.7, 1.5,
                       100000.0, 1000000.0));
    check("%.14g (Lua sayıları)", fmt_is("0.1 3.1415926535898 1e+100", "%.14g %.14g %.14g", 0.1, M_PI, 1e100));
    check("%.17g tam gösterim", fmt_is("0.10000000000000001", "%.17g", 0.1));
    check("%a", fmt_is("0x1p+0 0x1.8p+1 -0x1.999999999999ap-4", "%a %a %a", 1.0, 3.0, -0.1));
    check("inf/nan", fmt_is("inf -INF nan", "%f %F %g", INFINITY, -INFINITY, NAN));
    check("sıfır dolgulu ondalık", fmt_is("-0003.14 +3.1", "%08.2f %+.1f", -3.14159, 3.14));
    check("%#g sondaki sıfırlar", fmt_is("1.00000 1.", "%#g %#.0f", 1.0, 1.0));
    check("%c %% %p", fmt_is("A % 0x10", "%c %% %p", 'A', (void *)16));
    check("%s NULL", fmt_is("(null)", "%s", (char *)NULL));
    char small[8];
    int n = snprintf(small, sizeof small, "%s", "uzun bir metin");
    check("snprintf kırpma ve dönüş değeri", n == 14 && strcmp(small, "uzun bi") == 0);
    char *dyn;
    check("asprintf", asprintf(&dyn, "%d-%s", 5, "beş") == 6 && strcmp(dyn, "5-beş") == 0);
    free(dyn);
    int pos;
    char tmp[32];
    sprintf(tmp, "abc%ndef", &pos);
    check("%n", pos == 3);
    check("büyük %f (1e300)", snprintf(NULL, 0, "%f", 1e300) == 308);
}

static void test_scanf(void)
{
    puts("scanf:");
    int a, b;
    unsigned x;
    char w[16];
    double d;
    float f;
    char ch;
    check("sscanf %d %x %s %lf",
          sscanf("12 -5 ff kelime 2.5e3", "%d %d %x %15s %lf", &a, &b, &x, w, &d) == 5 && a == 12 && b == -5 &&
              x == 255 && !strcmp(w, "kelime") && d == 2500.0);
    check("sscanf %f %[ ] %c", sscanf("1.25 abc;x", "%f %[a-z];%c", &f, w, &ch) == 3 && f == 1.25f && !strcmp(w, "abc") && ch == 'x');
    check("sscanf genişlik ve %*", sscanf("123456", "%2d%*2d%d", &a, &b) == 2 && a == 12 && b == 56);
    check("sscanf %i önekler", sscanf("0x1A 010 9", "%i %i %i", &a, &b, (int *)&x) == 3 && a == 26 && b == 8 && x == 9);
    check("sscanf eşleşmeme", sscanf("abc", "%d", &a) == 0);
    check("sscanf boş girdi → EOF", sscanf("", "%d", &a) == EOF);
}

static void test_strtod(void)
{
    puts("strtod / strtol:");
    char *end;
    check("strtod ondalık", strtod("  -12.5e-1xyz", &end) == -1.25 && *end == 'x');
    check("strtod doğru yuvarlama", strtod("0.1", NULL) == 0.1 && strtod("2.2250738585072014e-308", NULL) == DBL_MIN);
    check("strtod uzun girdi",
          strtod("3.14159265358979323846264338327950288419716939937510582097494459", NULL) == M_PI);
    check("strtod onaltılık", strtod("0x1.8p3", &end) == 12.0 && *end == 0 && strtod("0X.8", NULL) == 0.5);
    check("strtod inf/nan", isinf(strtod("-Infinity", NULL)) && isnan(strtod("nan(123)", &end)) && *end == 0);
    errno = 0;
    check("strtod taşma → ERANGE", strtod("1e999", NULL) == HUGE_VAL && errno == ERANGE);
    errno = 0;
    check("strtod alttan taşma → ERANGE", strtod("1e-999", NULL) == 0 && errno == ERANGE);
    check("strtod geçersiz", strtod("abc", &end) == 0 && !strcmp(end, "abc"));
    check("strtod \"1e\" yalnızca 1", strtod("1e+", &end) == 1 && !strcmp(end, "e+"));
    check("strtol tabanlar", strtol("-0x7f", NULL, 16) == -127 && strtol("0755", NULL, 0) == 493 &&
                                 strtol("z", NULL, 36) == 35);
    errno = 0;
    check("strtol taşma", strtol("99999999999999999999", NULL, 10) == LONG_MAX && errno == ERANGE);
    check("strtoul eksi", strtoul("-1", NULL, 10) == ULONG_MAX);
    check("atoi", atoi(" 42abc") == 42);
}

static void test_string(void)
{
    puts("string:");
    char buf[64];
    strcpy(buf, "Merhaba");
    strcat(buf, " Larp");
    check("strcpy/strcat/strlen", !strcmp(buf, "Merhaba Larp") && strlen(buf) == 12);
    check("strncmp/strcasecmp", strncmp("abcd", "abce", 3) == 0 && strcasecmp("LaRp", "lArP") == 0);
    check("strchr/strrchr/strstr", strchr(buf, 'a') == buf + 4 && strrchr(buf, 'a') == buf + 9 && strstr(buf, "Larp") == buf + 8);
    check("strspn/strcspn/strpbrk", strspn("aabbc", "ab") == 4 && strcspn("hello", "lo") == 2 && *strpbrk("hello", "ol") == 'l');
    char t[] = "a,b,,c";
    char *save, *p1 = strtok_r(t, ",", &save), *p2 = strtok_r(NULL, ",", &save), *p3 = strtok_r(NULL, ",", &save);
    check("strtok_r", !strcmp(p1, "a") && !strcmp(p2, "b") && !strcmp(p3, "c") && !strtok_r(NULL, ",", &save));
    char *d = strdup("kopya");
    check("strdup/strndup", !strcmp(d, "kopya") && !strcmp(strndup("abcdef", 3), "abc"));
    free(d);
    memset(buf, 'x', 10);
    memmove(buf + 2, buf, 5);
    check("memset/memmove/memchr/memcmp", memchr(buf, 'x', 10) == buf && memcmp("abc", "abd", 3) < 0);
    check("strerror", !strcmp(strerror(ENOENT), "Böyle bir dosya ya da dizin yok"));
    check("strlcpy", strlcpy(buf, "uzun metin", 5) == 10 && !strcmp(buf, "uzun"));
    check("ctype", isalpha('a') && !isalpha('1') && isdigit('7') && isspace('\t') && toupper('q') == 'Q' && isxdigit('F'));
}

static int cmp_int(const void *a, const void *b)
{
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

static void test_stdlib(void)
{
    puts("stdlib:");
    int v[1000];
    srand(7);
    for (int i = 0; i < 1000; i++)
        v[i] = rand() % 500;
    qsort(v, 1000, sizeof v[0], cmp_int);
    int sorted = 1;
    for (int i = 1; i < 1000; i++)
        sorted &= v[i - 1] <= v[i];
    check("qsort (1000 öğe)", sorted);
    int key = v[500];
    int *found = bsearch(&key, v, 1000, sizeof v[0], cmp_int);
    check("bsearch", found && *found == key);
    /* malloc: çok sayıda farklı boyut, yeniden boyutlandırma, hizalama */
    void *ptrs[200];
    int ok = 1;
    for (int i = 0; i < 200; i++) {
        ptrs[i] = malloc((size_t)(i * 37 % 5000) + 1);
        ok &= ptrs[i] != NULL && ((uintptr_t)ptrs[i] & 15) == 0;
        memset(ptrs[i], i, (size_t)(i * 37 % 5000) + 1);
    }
    for (int i = 0; i < 200; i += 2) {
        ptrs[i] = realloc(ptrs[i], 10000);
        ok &= ((unsigned char *)ptrs[i])[0] == (unsigned char)i;
    }
    for (int i = 0; i < 200; i++)
        free(ptrs[i]);
    check("malloc/realloc/free (200 blok, 16 hizalı)", ok);
    void *al = aligned_alloc(4096, 100);
    check("aligned_alloc 4096", al && ((uintptr_t)al & 4095) == 0);
    free(al);
    int *z = calloc(1000, sizeof(int));
    int zero = 1;
    for (int i = 0; i < 1000; i++)
        zero &= z[i] == 0;
    check("calloc sıfırlar", zero);
    free(z);
    check("setenv/getenv/unsetenv", setenv("LARP_TEST", "evet", 1) == 0 && !strcmp(getenv("LARP_TEST"), "evet") &&
                                        unsetenv("LARP_TEST") == 0 && !getenv("LARP_TEST"));
    check("abs/div", abs(-5) == 5 && div(17, 5).quot == 3 && div(17, 5).rem == 2);
}

static void test_math(void)
{
    puts("math:");
    check("sqrt/pow/exp/log", sqrt(2.0) == M_SQRT2 && pow(2, 10) == 1024 && fabs(exp(1.0) - M_E) < 1e-15 &&
                                  log(M_E) == 1.0);
    check("sin/cos/atan2", fabs(sin(M_PI / 6) - 0.5) < 1e-15 && cos(0) == 1 && fabs(atan2(1, 1) - M_PI_4) < 1e-15);
    check("floor/ceil/round/trunc/fmod", floor(-2.5) == -3 && ceil(2.1) == 3 && round(2.5) == 3 && trunc(-2.7) == -2 &&
                                            fmod(7.5, 2) == 1.5);
    int e;
    check("frexp/ldexp/modf", frexp(8.0, &e) == 0.5 && e == 4 && ldexp(0.75, 3) == 6.0);
    double ip;
    check("modf", modf(3.25, &ip) == 0.25 && ip == 3);
    check("isnan/isinf/signbit", isnan(NAN) && isinf(-INFINITY) && signbit(-0.0) && !signbit(0.0) && isfinite(1.0));
    check("float sürümleri", sqrtf(4.0f) == 2.0f && fabsf(-1.5f) == 1.5f);
    check("hypot/cbrt/log2/log10", hypot(3, 4) == 5 && cbrt(27) == 3 && log2(1024) == 10 && log10(1000) == 3);
}

static void test_files(void)
{
    puts("dosyalar:");
    const char *path = "/tmp/ctest.txt";
    FILE *f = fopen(path, "w");
    check("fopen w", f != NULL);
    if (!f)
        return;
    for (int i = 0; i < 1000; i++)
        fprintf(f, "satır %d\n", i);
    check("fclose", fclose(f) == 0);
    f = fopen(path, "r");
    char line[64];
    int count = 0;
    while (fgets(line, sizeof line, f))
        count++;
    check("fgets 1000 satır", count == 1000 && feof(f));
    rewind(f);
    fgets(line, sizeof line, f);
    check("rewind + fgets", !strcmp(line, "satır 0\n"));
    check("ftell", ftell(f) == (long)strlen("satır 0\n"));
    fseek(f, -9, SEEK_END);
    fgets(line, sizeof line, f);
    check("fseek SEEK_END", !strcmp(line, "tır 999\n")); /* ı iki bayt */
    fseek(f, 0, SEEK_SET);
    int c = fgetc(f);
    ungetc('X', f);
    check("ungetc", c == 's' && fgetc(f) == 'X');
    fclose(f);
    f = fopen(path, "a+");
    fputs("son\n", f);
    fseek(f, 0, SEEK_SET);
    check("a+ okuma/yazma", fgetc(f) == 's');
    fclose(f);
    struct stat st;
    check("stat boyut/tür", stat(path, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 9000);
    int fd = open(path, O_RDONLY);
    char b4[4];
    check("open/read/lseek/close", fd >= 0 && read(fd, b4, 4) == 4 && lseek(fd, 0, SEEK_CUR) == 4 && close(fd) == 0);
    check("rename/access", rename(path, "/tmp/ctest2.txt") == 0 && access("/tmp/ctest2.txt", R_OK) == 0 &&
                               access(path, F_OK) == -1 && errno == ENOENT);
    check("unlink", unlink("/tmp/ctest2.txt") == 0);
    check("fopen yok → ENOENT", fopen("/yok/dosya", "r") == NULL && errno == ENOENT);
    check("mkdir/rmdir", mkdir("/tmp/cdir", 0755) == 0 && mkdir("/tmp/cdir", 0755) == -1 && errno == EEXIST);
    FILE *g = fopen("/tmp/cdir/a", "w");
    fclose(g);
    DIR *dir = opendir("/tmp/cdir");
    struct dirent *de;
    int seen = 0;
    while ((de = readdir(dir)))
        seen += !strcmp(de->d_name, "a") && de->d_type == DT_REG;
    closedir(dir);
    check("opendir/readdir", seen == 1);
    unlink("/tmp/cdir/a");
    check("rmdir", rmdir("/tmp/cdir") == 0);
    char *mbuf;
    size_t msize;
    FILE *m = open_memstream(&mbuf, &msize);
    fprintf(m, "bellek %d", 42);
    fclose(m);
    check("open_memstream", !strcmp(mbuf, "bellek 42") && msize == 9);
    free(mbuf);
    char fixed[] = "a b c";
    m = fmemopen(fixed, strlen(fixed), "r");
    char w1[4], w2[4];
    check("fmemopen + fscanf", fscanf(m, "%3s %3s", w1, w2) == 2 && !strcmp(w2, "b"));
    fclose(m);
    char tmpl[] = "/tmp/ctXXXXXX";
    int t = mkstemp(tmpl);
    check("mkstemp", t >= 0 && strncmp(tmpl, "/tmp/ct", 7) == 0 && strcmp(tmpl + 7, "XXXXXX") != 0);
    close(t);
    unlink(tmpl);
    FILE *tf = tmpfile();
    fputs("geçici", tf);
    rewind(tf);
    check("tmpfile", fgets(line, sizeof line, tf) && !strcmp(line, "geçici"));
    fclose(tf);
    char cwd[256];
    check("getcwd/chdir", chdir("/tmp") == 0 && getcwd(cwd, sizeof cwd) && !strcmp(cwd, "/tmp"));
    char rp[256];
    check("realpath", realpath("/tmp/../bin/./lsh", rp) && !strcmp(rp, "/bin/lsh"));
}

static jmp_buf jb;
static volatile int jumped;

static void jump_back(int depth)
{
    if (depth == 0)
        longjmp(jb, 7);
    jump_back(depth - 1);
}

static volatile sig_atomic_t got_signal;
static void on_usr1(int sig) { got_signal = sig; }
static void on_alarm(int sig) { got_signal = sig; }

static void test_process(void)
{
    puts("süreçler ve sinyaller:");
    int r = setjmp(jb);
    if (r == 0) {
        jumped = 1;
        jump_back(10);
    }
    check("setjmp/longjmp", r == 7 && jumped);
    check("signal + raise", signal(SIGUSR1, on_usr1) != SIG_ERR && raise(SIGUSR1) == 0 && got_signal == SIGUSR1);
    struct sigaction sa = {0};
    sa.sa_handler = on_alarm;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGALRM, &sa, NULL);
    got_signal = 0;
    alarm(1);
    pause();
    check("sigaction + alarm + pause", got_signal == SIGALRM);
    sigset_t set, old;
    sigemptyset(&set);
    sigaddset(&set, SIGUSR1);
    sigprocmask(SIG_BLOCK, &set, &old);
    got_signal = 0;
    raise(SIGUSR1);
    int held = got_signal == 0;
    sigset_t pend;
    sigpending(&pend);
    held &= sigismember(&pend, SIGUSR1);
    sigprocmask(SIG_SETMASK, &old, NULL);
    check("sigprocmask engelleme", held && got_signal == SIGUSR1);
    sigjmp_buf sjb;
    sigprocmask(SIG_BLOCK, &set, NULL);
    if (sigsetjmp(sjb, 1) == 0) {
        sigprocmask(SIG_UNBLOCK, &set, NULL);
        siglongjmp(sjb, 1);
    }
    sigset_t now;
    sigprocmask(SIG_BLOCK, NULL, &now);
    check("sigsetjmp maskeyi geri yükler", sigismember(&now, SIGUSR1) == 1);
    sigprocmask(SIG_UNBLOCK, &set, NULL);

    pid_t pid;
    char *argv[] = {"ctest", "alt", "7", NULL};
    setenv("CTEST_ENV", "geçti", 1);
    int e = posix_spawn(&pid, "/bin/ctest", NULL, NULL, argv, environ);
    int st = 0;
    check("posix_spawn + waitpid + ortam", e == 0 && waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 7);
    char *argv2[] = {"ctest", "çök", NULL};
    posix_spawn(&pid, "/bin/ctest", NULL, NULL, argv2, NULL);
    waitpid(pid, &st, 0);
    check("WIFSIGNALED / WTERMSIG", WIFSIGNALED(st) && WTERMSIG(st) == SIGSEGV);
    FILE *p = popen("echo boru-testi", "r");
    char line[64] = "";
    if (p) {
        fgets(line, sizeof line, p);
        int pst = pclose(p);
        check("popen/pclose", !strcmp(line, "boru-testi\n") && WIFEXITED(pst) && WEXITSTATUS(pst) == 0);
    } else {
        check("popen/pclose", 0);
    }
    int sst = system("exit 3");
    check("system", WIFEXITED(sst) && WEXITSTATUS(sst) == 3);
    check("getpid/getppid", getpid() > 0 && getppid() >= 0);
    struct utsname u;
    check("uname", uname(&u) == 0 && !strcmp(u.sysname, "Larp"));
    int fds[2];
    check("pipe + write + read", pipe(fds) == 0 && write(fds[1], "xy", 2) == 2 && read(fds[0], line, 2) == 2 &&
                                    line[0] == 'x');
    int d = dup(fds[1]);
    check("dup", d > fds[1] || d >= 0);
    close(d);
    close(fds[0]);
    close(fds[1]);
    void *map = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check("mmap anonim", map != MAP_FAILED && ((char *)map)[100] == 0);
    ((char *)map)[100] = 5;
    check("munmap", munmap(map, 8192) == 0);
}

static void test_time(void)
{
    puts("zaman:");
    time_t t = 1700000000;
    struct tm tm;
    gmtime_r(&t, &tm);
    check("gmtime", tm.tm_year == 123 && tm.tm_mon == 10 && tm.tm_mday == 14 && tm.tm_hour == 22 && tm.tm_min == 13 &&
                        tm.tm_wday == 2 && tm.tm_yday == 317);
    check("timegm", timegm(&tm) == t);
    char buf[64];
    strftime(buf, sizeof buf, "%Y-%m-%d %H:%M:%S %a %b %j", &tm);
    check("strftime", !strcmp(buf, "2023-11-14 22:13:20 Tue Nov 318"));
    struct tm leap = {0};
    leap.tm_year = 124;
    leap.tm_mon = 1;
    leap.tm_mday = 30; /* 30 Şubat 2024 → 1 Mart */
    timegm(&leap);
    check("timegm normalleştirme (artık yıl)", leap.tm_mon == 2 && leap.tm_mday == 1);
    time_t now = time(NULL);
    check("time > 2020", now > 1577836800);
    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    usleep(20000);
    clock_gettime(CLOCK_MONOTONIC, &b);
    long ms = (b.tv_sec - a.tv_sec) * 1000 + (b.tv_nsec - a.tv_nsec) / 1000000;
    check("usleep 20 ms + CLOCK_MONOTONIC", ms >= 19 && ms < 200);
    struct timeval tv;
    check("gettimeofday", gettimeofday(&tv, NULL) == 0 && tv.tv_sec >= now - 1 && tv.tv_usec < 1000000);
    struct tm lt;
    localtime_r(&now, &lt);
    check("localtime/mktime gidiş-dönüş", mktime(&lt) == now);
}

static void test_misc(void)
{
    puts("diğer:");
    char *argv[] = {"prog", "-ab", "-c", "değer", "-d5", "dosya", NULL};
    int argc = 6, a = 0, bflag = 0;
    const char *cval = NULL, *dval = NULL;
    int c;
    optind = 1;
    while ((c = getopt(argc, argv, "abc:d:")) != -1) {
        if (c == 'a')
            a = 1;
        else if (c == 'b')
            bflag = 1;
        else if (c == 'c')
            cval = optarg;
        else if (c == 'd')
            dval = optarg;
    }
    check("getopt", a && bflag && cval && !strcmp(cval, "değer") && dval && !strcmp(dval, "5") && optind == 5);
    check("setlocale/localeconv", setlocale(LC_ALL, "") != NULL && !strcmp(localeconv()->decimal_point, "."));
    wchar_t wc;
    check("mbtowc UTF-8", mbtowc(&wc, "ğ", 4) == 2 && wc == 0x11f);
    errno = 0;
    check("errno", close(9999) == -1 && errno == EBADF);
    check("isatty(dosya) = 0", isatty(open("/bin/lsh", O_RDONLY)) == 0);
}

int main(int argc, char **argv)
{
    if (argc > 1 && !strcmp(argv[1], "alt")) {
        const char *v = getenv("CTEST_ENV");
        return v && !strcmp(v, "geçti") ? atoi(argv[2]) : 1;
    }
    if (argc > 1 && !strcmp(argv[1], "çök")) {
        *(volatile int *)16 = 1;
        return 0;
    }
    printf("\x1b[1mLarp C kütüphanesi testi\x1b[0m (pid %d)\n", getpid());
    test_printf();
    test_scanf();
    test_strtod();
    test_string();
    test_stdlib();
    test_math();
    test_files();
    test_process();
    test_time();
    test_misc();
    printf("\n%d test: %d başarılı, %d başarısız\n", passed + failed, passed, failed);
    if (failed == 0)
        puts("CTEST TAMAM");
    return failed != 0;
}
