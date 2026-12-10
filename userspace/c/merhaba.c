/* Larp'ta ilk C programı */
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(int argc, char **argv)
{
    const char *user = getenv("USER");
    printf("Merhaba %s! Bu program C ile yazıldı (pid %d).\n", user ? user : "dünya", getpid());
    for (int i = 1; i < argc; i++)
        printf("  argüman %d: %s\n", i, argv[i]);
    return 0;
}
