#ifndef _DLFCN_H
#define _DLFCN_H

#include <_larp.h>

/* Larp'ta dinamik bağlama yok: bu işlevler her zaman başarısız olur. */
#define RTLD_LAZY 1
#define RTLD_NOW 2
#define RTLD_GLOBAL 0x100
#define RTLD_LOCAL 0
#define RTLD_DEFAULT ((void *)0)

__BEGIN_DECLS
void *dlopen(const char *path, int flags);
void *dlsym(void *__restrict h, const char *__restrict name);
int dlclose(void *h);
char *dlerror(void);
__END_DECLS

#endif
