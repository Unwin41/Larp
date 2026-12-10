#ifndef _STRINGS_H
#define _STRINGS_H

#include <_larp.h>

#ifndef _SIZE_T_DEFINED_LARP
#define _SIZE_T_DEFINED_LARP
typedef __larp_size_t size_t;
#endif

__BEGIN_DECLS
int strcasecmp(const char *a, const char *b);
int strncasecmp(const char *a, const char *b, size_t n);
int bcmp(const void *a, const void *b, size_t n);
void bcopy(const void *src, void *dst, size_t n);
void bzero(void *s, size_t n);
void explicit_bzero(void *s, size_t n);
int ffs(int v);
char *index(const char *s, int c);
char *rindex(const char *s, int c);
__END_DECLS

#endif
