/* stdio iç yapıları (yalnızca libc içinde) */
#ifndef _LARP_STDIO_IMPL_H
#define _LARP_STDIO_IMPL_H

#include <stdio.h>
#include <sys/types.h>

#define F_READ 1
#define F_WRITE 2
#define F_APPEND 4
#define F_EOF 8
#define F_ERR 16
#define F_OWNBUF 32   /* buf malloc ile ayrıldı */
#define F_STATIC 64   /* FILE yapısı statik (stdin/stdout/stderr) */
#define F_LASTWRITE 128
#define F_LASTREAD 256

struct _FILE {
    int fd;
    int flags;
    int bufmode;
    unsigned char *buf;
    size_t size;
    size_t rpos, rend;  /* okuma arabelleği [rpos, rend) */
    size_t wpos;        /* yazılmayı bekleyen bayt */
    unsigned char ub[8];
    int nub;            /* ungetc ile geri itilen baytlar */
    pid_t pid;          /* popen */
    /* Arka uç */
    ssize_t (*read)(FILE *, unsigned char *, size_t);
    ssize_t (*write)(FILE *, const unsigned char *, size_t);
    off_t (*seek)(FILE *, off_t, int);
    int (*close)(FILE *);
    void *cookie;
    struct _FILE *prev, *next;
};

/* printf çıktı hedefi */
struct __sink {
    void (*put)(struct __sink *, const char *, size_t);
    size_t count;
    void *ctx;
    int err;
};

int __vformat(struct __sink *sink, const char *fmt, va_list ap);
int __flush_all(void);
int __stdio_flush_line_buffered(void);

#endif
