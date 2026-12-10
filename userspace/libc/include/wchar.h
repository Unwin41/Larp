#ifndef _WCHAR_H
#define _WCHAR_H

#include <_larp.h>
#include <stdarg.h>

#ifndef _SIZE_T_DEFINED_LARP
#define _SIZE_T_DEFINED_LARP
typedef __larp_size_t size_t;
#endif
#ifndef __cplusplus
#ifndef _WCHAR_T_DEFINED_LARP
#define _WCHAR_T_DEFINED_LARP
typedef int wchar_t;
#endif
#endif
typedef unsigned int wint_t;
typedef struct {
    unsigned __state;
} mbstate_t;

#define WEOF ((wint_t)-1)

__BEGIN_DECLS
size_t wcslen(const wchar_t *s);
int wcscmp(const wchar_t *a, const wchar_t *b);
wchar_t *wcscpy(wchar_t *__restrict d, const wchar_t *__restrict s);
size_t mbrtowc(wchar_t *__restrict pwc, const char *__restrict s, size_t n, mbstate_t *__restrict ps);
size_t wcrtomb(char *__restrict s, wchar_t wc, mbstate_t *__restrict ps);
int mbsinit(const mbstate_t *ps);
int wcwidth(wchar_t wc);
__END_DECLS

#endif
