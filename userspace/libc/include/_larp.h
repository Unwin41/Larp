/* Larp C kütüphanesi: ortak iç tanımlar. Doğrudan dahil etmeyin. */
#ifndef _LARP_H
#define _LARP_H

#ifdef __cplusplus
#define __BEGIN_DECLS extern "C" {
#define __END_DECLS }
#else
#define __BEGIN_DECLS
#define __END_DECLS
#endif

#if defined(__GNUC__) || defined(__clang__)
#define __noreturn __attribute__((__noreturn__))
#define __printflike(f, a) __attribute__((__format__(__printf__, f, a)))
#define __scanflike(f, a) __attribute__((__format__(__scanf__, f, a)))
#else
#define __noreturn
#define __printflike(f, a)
#define __scanflike(f, a)
#endif

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 199901L
#define __restrict restrict
#elif !defined(__GNUC__)
#define __restrict
#endif

#ifndef NULL
#ifdef __cplusplus
#define NULL 0
#else
#define NULL ((void *)0)
#endif
#endif

typedef unsigned long __larp_size_t;
typedef long __larp_ssize_t;

#endif
