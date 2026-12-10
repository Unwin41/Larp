/* exit, atexit, quick_exit.
 *
 * Ayrı bir arşiv üyesidir: TinyCC `-run` ile çalıştırırken kendi exit/atexit
 * sürümlerini (runmain.o) bağlar; bunlar libc.a'daki başka sembollerle aynı
 * nesnede olsaydı "iki kez tanımlı" hatası çıkardı.
 */

#include <stdlib.h>

int __flush_all(void);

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

