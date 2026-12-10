/* Larp üzerinde TinyCC ile derlenen sınama programı. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct nokta { int x, y; };

static int fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }

static int karsilastir(const void *a, const void *b) {
    return *(const int *)a - *(const int *)b;
}

int main(int argc, char **argv) {
    int dizi[] = { 5, 3, 9, 1, 7 };
    qsort(dizi, 5, sizeof(int), karsilastir);
    struct nokta p = { 3, 4 };
    char *s = malloc(32);
    snprintf(s, 32, "%s-%d", "larp", fib(15));
    double d = 1.5 * 4;
    printf("sirali=%d%d%d%d%d fib=%s alan=%d d=%.2f argc=%d\n",
           dizi[0], dizi[1], dizi[2], dizi[3], dizi[4], s, p.x * p.y, d, argc);
    free(s);
    puts("TCC TAMAM");
    return strlen("abc") == 3 ? 0 : 1;
}
