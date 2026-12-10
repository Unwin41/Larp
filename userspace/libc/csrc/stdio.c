/* stdio: arabellekli FILE akışları */
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "stdio_impl.h"

extern int __larp_open(const char *path, int flags, unsigned mode);

static ssize_t fd_read(FILE *f, unsigned char *b, size_t n)
{
    return read(f->fd, b, n);
}

static ssize_t fd_write(FILE *f, const unsigned char *b, size_t n)
{
    size_t done = 0;
    while (done < n) {
        ssize_t r = write(f->fd, b + done, n - done);
        if (r < 0) {
            if (errno == EINTR)
                continue;
            return done ? (ssize_t)done : -1;
        }
        if (r == 0)
            break;
        done += (size_t)r;
    }
    return (ssize_t)done;
}

static off_t fd_seek(FILE *f, off_t off, int whence)
{
    return lseek(f->fd, off, whence);
}

static int fd_close(FILE *f)
{
    return close(f->fd);
}

static unsigned char stdin_buf[BUFSIZ], stdout_buf[BUFSIZ];

static FILE f_stdin = {
    .fd = 0, .flags = F_READ | F_STATIC, .bufmode = _IOLBF, .buf = stdin_buf, .size = sizeof stdin_buf,
    .read = fd_read, .write = fd_write, .seek = fd_seek, .close = fd_close,
};
static FILE f_stdout = {
    .fd = 1, .flags = F_WRITE | F_STATIC, .bufmode = -1, .buf = stdout_buf, .size = sizeof stdout_buf,
    .read = fd_read, .write = fd_write, .seek = fd_seek, .close = fd_close,
};
static FILE f_stderr = {
    .fd = 2, .flags = F_WRITE | F_STATIC, .bufmode = _IONBF, .buf = NULL, .size = 0,
    .read = fd_read, .write = fd_write, .seek = fd_seek, .close = fd_close,
};

FILE *const stdin = &f_stdin;
FILE *const stdout = &f_stdout;
FILE *const stderr = &f_stderr;

/* Açık akışlar listesi (exit'te boşaltmak için) */
static FILE *open_files;

static void link_file(FILE *f)
{
    f->next = open_files;
    f->prev = NULL;
    if (open_files)
        open_files->prev = f;
    open_files = f;
}

static void unlink_file(FILE *f)
{
    if (f->prev)
        f->prev->next = f->next;
    else if (open_files == f)
        open_files = f->next;
    if (f->next)
        f->next->prev = f->prev;
}

/* stdout'un arabellek kipi ilk kullanımda belirlenir (terminal: satır). */
static void init_mode(FILE *f)
{
    if (f->bufmode == -1)
        f->bufmode = isatty(f->fd) ? _IOLBF : _IOFBF;
}

static int ensure_buf(FILE *f)
{
    init_mode(f);
    if (f->bufmode == _IONBF || f->buf)
        return 0;
    f->buf = malloc(BUFSIZ);
    if (!f->buf) {
        f->bufmode = _IONBF;
        return 0;
    }
    f->size = BUFSIZ;
    f->flags |= F_OWNBUF;
    return 0;
}

static int flush_write(FILE *f)
{
    if (f->wpos) {
        ssize_t r = f->write(f, f->buf, f->wpos);
        if (r < 0 || (size_t)r < f->wpos) {
            f->flags |= F_ERR;
            if (r > 0) {
                memmove(f->buf, f->buf + r, f->wpos - (size_t)r);
                f->wpos -= (size_t)r;
            }
            return EOF;
        }
        f->wpos = 0;
    }
    return 0;
}

/* Okumadan yazmaya geçerken okunmamış arabelleği geri sar. */
static void drop_read(FILE *f)
{
    size_t unread = f->rend - f->rpos + (size_t)f->nub;
    if (unread && f->seek)
        f->seek(f, -(off_t)unread, SEEK_CUR);
    f->rpos = f->rend = 0;
    f->nub = 0;
}

static int to_write(FILE *f)
{
    if (!(f->flags & F_WRITE)) {
        f->flags |= F_ERR;
        errno = EBADF;
        return EOF;
    }
    if (f->flags & F_LASTREAD)
        drop_read(f);
    f->flags = (f->flags & ~F_LASTREAD) | F_LASTWRITE;
    return 0;
}

static int to_read(FILE *f)
{
    if (!(f->flags & F_READ)) {
        f->flags |= F_ERR;
        errno = EBADF;
        return EOF;
    }
    if (f->flags & F_LASTWRITE) {
        if (flush_write(f))
            return EOF;
    }
    f->flags = (f->flags & ~F_LASTWRITE) | F_LASTREAD;
    return 0;
}

int fflush(FILE *f)
{
    if (!f)
        return __flush_all();
    if (f->flags & F_LASTWRITE)
        return flush_write(f);
    if ((f->flags & F_LASTREAD) && f->seek) {
        drop_read(f);
        f->flags &= ~F_LASTREAD;
    }
    return 0;
}

int __flush_all(void)
{
    int r = 0;
    if (fflush(stdout))
        r = EOF;
    if (fflush(stderr))
        r = EOF;
    for (FILE *f = open_files; f; f = f->next)
        if ((f->flags & F_LASTWRITE) && fflush(f))
            r = EOF;
    return r;
}

/* tcc -run, programı kendi exit()'iyle bitirir ve yalnızca .fini_array'i
 * çalıştırır; tamponlar bu yıkıcıyla boşaltılır. Normal çıkışta exit()
 * zaten boşaltmıştır; ikinci çağrı zararsızdır. */
__attribute__((destructor)) static void stdio_fini(void)
{
    __flush_all();
}

int __stdio_flush_line_buffered(void)
{
    if ((stdout->flags & F_LASTWRITE) && stdout->bufmode == _IOLBF)
        flush_write(stdout);
    for (FILE *f = open_files; f; f = f->next)
        if ((f->flags & F_LASTWRITE) && f->bufmode == _IOLBF)
            flush_write(f);
    return 0;
}

static size_t write_bytes(FILE *f, const unsigned char *s, size_t n)
{
    if (to_write(f))
        return 0;
    ensure_buf(f);
    if (f->bufmode == _IONBF) {
        if (flush_write(f))
            return 0;
        ssize_t r = f->write(f, s, n);
        if (r < 0 || (size_t)r < n)
            f->flags |= F_ERR;
        return r < 0 ? 0 : (size_t)r;
    }
    size_t done = 0;
    while (done < n) {
        if (f->wpos == f->size && flush_write(f))
            return done;
        size_t room = f->size - f->wpos;
        size_t k = n - done < room ? n - done : room;
        /* Arabellek boşken büyük yazımlar doğrudan gider. */
        if (f->wpos == 0 && n - done >= f->size) {
            ssize_t r = f->write(f, s + done, n - done);
            if (r < 0 || (size_t)r < n - done) {
                f->flags |= F_ERR;
                return done + (r > 0 ? (size_t)r : 0);
            }
            return n;
        }
        memcpy(f->buf + f->wpos, s + done, k);
        f->wpos += k;
        done += k;
    }
    if (f->bufmode == _IOLBF && memchr(s, '\n', n) && flush_write(f))
        return n;
    return n;
}

/* Arabelleği doldurur; okunacak bayt sayısını döner (0: EOF/hata). */
static size_t refill(FILE *f)
{
    ensure_buf(f);
    if (f == stdin || f->bufmode != _IOFBF)
        __stdio_flush_line_buffered();
    unsigned char one;
    unsigned char *dst = f->buf ? f->buf : &one;
    size_t cap = f->buf ? f->size : 1;
    ssize_t r;
    do
        r = f->read(f, dst, cap);
    while (r < 0 && errno == EINTR);
    if (r <= 0) {
        f->flags |= r < 0 ? F_ERR : F_EOF;
        return 0;
    }
    if (!f->buf) {
        f->ub[f->nub++] = one;
        return 1;
    }
    f->rpos = 0;
    f->rend = (size_t)r;
    return (size_t)r;
}

int fgetc(FILE *f)
{
    if (to_read(f))
        return EOF;
    if (f->nub)
        return f->ub[--f->nub];
    if (f->rpos < f->rend)
        return f->buf[f->rpos++];
    if (!refill(f))
        return EOF;
    if (f->nub)
        return f->ub[--f->nub];
    return f->buf[f->rpos++];
}

int getc(FILE *f) { return fgetc(f); }
int getchar(void) { return fgetc(stdin); }
int getc_unlocked(FILE *f) { return fgetc(f); }
int getchar_unlocked(void) { return fgetc(stdin); }

int ungetc(int c, FILE *f)
{
    if (c == EOF)
        return EOF;
    if (to_read(f))
        return EOF;
    if (f->rpos > 0 && f->rpos <= f->rend && !f->nub) {
        f->buf[--f->rpos] = (unsigned char)c;
    } else {
        if (f->nub == (int)sizeof f->ub)
            return EOF;
        f->ub[f->nub++] = (unsigned char)c;
    }
    f->flags &= ~F_EOF;
    return (unsigned char)c;
}

size_t fread(void *restrict ptr, size_t size, size_t n, FILE *restrict f)
{
    size_t total = size * n;
    if (!total)
        return 0;
    if (to_read(f))
        return 0;
    unsigned char *d = ptr;
    size_t got = 0;
    while (got < total && f->nub)
        d[got++] = f->ub[--f->nub];
    while (got < total) {
        if (f->rpos < f->rend) {
            size_t k = f->rend - f->rpos;
            if (k > total - got)
                k = total - got;
            memcpy(d + got, f->buf + f->rpos, k);
            f->rpos += k;
            got += k;
            continue;
        }
        ensure_buf(f);
        /* Büyük okumalar doğrudan hedefe. */
        if (total - got >= f->size || !f->buf) {
            ssize_t r = f->read(f, d + got, total - got);
            if (r < 0 && errno == EINTR)
                continue;
            if (r <= 0) {
                f->flags |= r < 0 ? F_ERR : F_EOF;
                break;
            }
            got += (size_t)r;
            continue;
        }
        if (!refill(f))
            break;
    }
    return got / size;
}

size_t fwrite(const void *restrict ptr, size_t size, size_t n, FILE *restrict f)
{
    size_t total = size * n;
    if (!total)
        return 0;
    return write_bytes(f, ptr, total) / size;
}

int fputc(int c, FILE *f)
{
    unsigned char b = (unsigned char)c;
    if (f->flags & F_LASTWRITE && f->buf && f->wpos < f->size && f->bufmode == _IOFBF) {
        f->buf[f->wpos++] = b;
        return b;
    }
    return write_bytes(f, &b, 1) == 1 ? b : EOF;
}

int putc(int c, FILE *f) { return fputc(c, f); }
int putchar(int c) { return fputc(c, stdout); }
int putc_unlocked(int c, FILE *f) { return fputc(c, f); }
int putchar_unlocked(int c) { return fputc(c, stdout); }

int fputs(const char *restrict s, FILE *restrict f)
{
    size_t n = strlen(s);
    return write_bytes(f, (const unsigned char *)s, n) == n ? 0 : EOF;
}

int puts(const char *s)
{
    if (fputs(s, stdout) == EOF || fputc('\n', stdout) == EOF)
        return EOF;
    return 0;
}

char *fgets(char *restrict s, int n, FILE *restrict f)
{
    if (n <= 0)
        return NULL;
    int i = 0;
    while (i < n - 1) {
        int c = fgetc(f);
        if (c == EOF)
            break;
        s[i++] = (char)c;
        if (c == '\n')
            break;
    }
    if (i == 0)
        return NULL;
    s[i] = 0;
    return s;
}

ssize_t getdelim(char **restrict line, size_t *restrict cap, int delim, FILE *restrict f)
{
    if (!line || !cap) {
        errno = EINVAL;
        return -1;
    }
    size_t len = 0;
    for (;;) {
        int c = fgetc(f);
        if (c == EOF) {
            if (len == 0)
                return -1;
            break;
        }
        if (len + 2 > *cap || !*line) {
            size_t nc = *cap < 64 ? 128 : *cap * 2;
            char *p = realloc(*line, nc);
            if (!p)
                return -1;
            *line = p;
            *cap = nc;
        }
        (*line)[len++] = (char)c;
        if (c == delim)
            break;
    }
    (*line)[len] = 0;
    return (ssize_t)len;
}

ssize_t getline(char **restrict line, size_t *restrict cap, FILE *restrict f)
{
    return getdelim(line, cap, '\n', f);
}

/* ───────────────────────── Açma / kapama ───────────────────────── */

static int parse_mode(const char *mode, int *oflags, int *fflags)
{
    int plus = strchr(mode, '+') != NULL;
    switch (*mode) {
    case 'r':
        *oflags = plus ? O_RDWR : O_RDONLY;
        *fflags = plus ? F_READ | F_WRITE : F_READ;
        break;
    case 'w':
        *oflags = (plus ? O_RDWR : O_WRONLY) | O_CREAT | O_TRUNC;
        *fflags = plus ? F_READ | F_WRITE : F_WRITE;
        break;
    case 'a':
        *oflags = (plus ? O_RDWR : O_WRONLY) | O_CREAT | O_APPEND;
        *fflags = (plus ? F_READ | F_WRITE : F_WRITE) | F_APPEND;
        break;
    default:
        errno = EINVAL;
        return -1;
    }
    if (strchr(mode, 'x'))
        *oflags |= O_EXCL;
    if (strchr(mode, 'e'))
        *oflags |= O_CLOEXEC;
    return 0;
}

static FILE *new_file(int fd, int fflags)
{
    FILE *f = calloc(1, sizeof *f);
    if (!f)
        return NULL;
    f->fd = fd;
    f->flags = fflags;
    f->bufmode = -1;
    f->read = fd_read;
    f->write = fd_write;
    f->seek = fd_seek;
    f->close = fd_close;
    link_file(f);
    return f;
}

FILE *fopen(const char *restrict path, const char *restrict mode)
{
    int of, ff;
    if (parse_mode(mode, &of, &ff))
        return NULL;
    int fd = __larp_open(path, of, 0666);
    if (fd < 0)
        return NULL;
    FILE *f = new_file(fd, ff);
    if (!f)
        close(fd);
    else if (ff & F_APPEND)
        lseek(fd, 0, SEEK_END);
    return f;
}

FILE *fdopen(int fd, const char *mode)
{
    int of, ff;
    if (parse_mode(mode, &of, &ff))
        return NULL;
    return new_file(fd, ff);
}

static void release(FILE *f)
{
    if (f->flags & F_OWNBUF)
        free(f->buf);
    f->buf = NULL;
    f->size = 0;
    f->flags &= ~F_OWNBUF;
}

int fclose(FILE *f)
{
    int r = fflush(f);
    if (f->close && f->close(f))
        r = EOF;
    release(f);
    if (f->flags & F_STATIC) {
        f->flags = F_STATIC | F_ERR;
        return r;
    }
    unlink_file(f);
    free(f);
    return r;
}

FILE *freopen(const char *restrict path, const char *restrict mode, FILE *restrict f)
{
    int of, ff;
    fflush(f);
    if (parse_mode(mode, &of, &ff))
        return NULL;
    if (!path) {
        f->flags = (f->flags & (F_STATIC | F_OWNBUF)) | ff;
        return f;
    }
    int fd = __larp_open(path, of, 0666);
    if (fd < 0)
        return NULL;
    if (f->fd >= 0 && fd != f->fd) {
        dup2(fd, f->fd);
        close(fd);
        fd = f->fd;
    }
    f->fd = fd;
    f->flags = (f->flags & (F_STATIC | F_OWNBUF)) | ff;
    f->rpos = f->rend = f->wpos = 0;
    f->nub = 0;
    f->read = fd_read;
    f->write = fd_write;
    f->seek = fd_seek;
    f->close = fd_close;
    return f;
}

int fileno(FILE *f)
{
    if (f->fd < 0) {
        errno = EBADF;
        return -1;
    }
    return f->fd;
}

int setvbuf(FILE *restrict f, char *restrict buf, int mode, size_t size)
{
    if (mode != _IOFBF && mode != _IOLBF && mode != _IONBF)
        return -1;
    fflush(f);
    release(f);
    f->bufmode = mode;
    if (mode != _IONBF) {
        if (buf && size) {
            f->buf = (unsigned char *)buf;
            f->size = size;
        }
    }
    return 0;
}

void setbuf(FILE *restrict f, char *restrict buf)
{
    setvbuf(f, buf, buf ? _IOFBF : _IONBF, BUFSIZ);
}

void setlinebuf(FILE *f)
{
    setvbuf(f, NULL, _IOLBF, 0);
}

/* ───────────────────────── Konumlama ───────────────────────── */

int fseeko(FILE *f, off_t off, int whence)
{
    if (!f->seek) {
        errno = ESPIPE;
        return -1;
    }
    if (f->flags & F_LASTWRITE && flush_write(f))
        return -1;
    if (whence == SEEK_CUR && f->flags & F_LASTREAD)
        off -= (off_t)(f->rend - f->rpos + (size_t)f->nub);
    f->rpos = f->rend = 0;
    f->nub = 0;
    f->flags &= ~(F_LASTREAD | F_LASTWRITE);
    if (f->seek(f, off, whence) < 0)
        return -1;
    f->flags &= ~F_EOF;
    return 0;
}

int fseek(FILE *f, long off, int whence)
{
    return fseeko(f, off, whence);
}

off_t ftello(FILE *f)
{
    if (!f->seek) {
        errno = ESPIPE;
        return -1;
    }
    off_t pos = f->seek(f, 0, SEEK_CUR);
    if (pos < 0)
        return -1;
    if (f->flags & F_LASTREAD)
        pos -= (off_t)(f->rend - f->rpos + (size_t)f->nub);
    if (f->flags & F_LASTWRITE) {
        if (f->flags & F_APPEND) {
            if (flush_write(f))
                return -1;
            return f->seek(f, 0, SEEK_CUR);
        }
        pos += (off_t)f->wpos;
    }
    return pos;
}

long ftell(FILE *f)
{
    return ftello(f);
}

void rewind(FILE *f)
{
    fseeko(f, 0, SEEK_SET);
    f->flags &= ~F_ERR;
}

int fgetpos(FILE *restrict f, fpos_t *restrict pos)
{
    off_t p = ftello(f);
    if (p < 0)
        return -1;
    pos->__pos = p;
    return 0;
}

int fsetpos(FILE *f, const fpos_t *pos)
{
    return fseeko(f, pos->__pos, SEEK_SET);
}

int feof(FILE *f) { return !!(f->flags & F_EOF); }
int ferror(FILE *f) { return !!(f->flags & F_ERR); }
void clearerr(FILE *f) { f->flags &= ~(F_EOF | F_ERR); }
void flockfile(FILE *f) { (void)f; }
void funlockfile(FILE *f) { (void)f; }

/* ───────────────────────── Bellek akışları ───────────────────────── */

struct memstream {
    unsigned char *buf;
    size_t len, pos, cap;
    char **outp;     /* open_memstream */
    size_t *outsize;
    int dynamic;
};

static void mem_publish(struct memstream *m)
{
    if (m->outp) {
        *m->outp = (char *)m->buf;
        *m->outsize = m->len;
    }
}

static ssize_t mem_read(FILE *f, unsigned char *b, size_t n)
{
    struct memstream *m = f->cookie;
    size_t k = m->pos < m->len ? m->len - m->pos : 0;
    if (k > n)
        k = n;
    memcpy(b, m->buf + m->pos, k);
    m->pos += k;
    return (ssize_t)k;
}

static ssize_t mem_write(FILE *f, const unsigned char *b, size_t n)
{
    struct memstream *m = f->cookie;
    if (f->flags & F_APPEND)
        m->pos = m->len;
    if (m->pos + n + 1 > m->cap) {
        if (!m->dynamic) {
            n = m->pos < m->cap ? m->cap - m->pos : 0;
        } else {
            size_t nc = m->cap ? m->cap : 64;
            while (nc < m->pos + n + 1)
                nc *= 2;
            unsigned char *p = realloc(m->buf, nc);
            if (!p)
                return -1;
            memset(p + m->cap, 0, nc - m->cap);
            m->buf = p;
            m->cap = nc;
        }
    }
    memcpy(m->buf + m->pos, b, n);
    m->pos += n;
    if (m->pos > m->len)
        m->len = m->pos;
    if (m->dynamic || m->len < m->cap)
        m->buf[m->len < m->cap ? m->len : m->cap - 1] = 0;
    mem_publish(m);
    return (ssize_t)n;
}

static off_t mem_seek(FILE *f, off_t off, int whence)
{
    struct memstream *m = f->cookie;
    off_t base = whence == SEEK_SET ? 0 : whence == SEEK_CUR ? (off_t)m->pos : (off_t)m->len;
    off_t p = base + off;
    if (p < 0 || (!m->dynamic && (size_t)p > m->cap)) {
        errno = EINVAL;
        return -1;
    }
    m->pos = (size_t)p;
    return p;
}

static int mem_close(FILE *f)
{
    struct memstream *m = f->cookie;
    mem_publish(m);
    if (!m->outp && m->dynamic)
        free(m->buf);
    free(m);
    return 0;
}

static FILE *mem_file(struct memstream *m, int fflags)
{
    FILE *f = new_file(-1, fflags);
    if (!f) {
        free(m);
        return NULL;
    }
    f->cookie = m;
    f->read = mem_read;
    f->write = mem_write;
    f->seek = mem_seek;
    f->close = mem_close;
    f->bufmode = _IONBF;
    return f;
}

FILE *fmemopen(void *restrict buf, size_t size, const char *restrict mode)
{
    int of, ff;
    if (parse_mode(mode, &of, &ff))
        return NULL;
    struct memstream *m = calloc(1, sizeof *m);
    if (!m)
        return NULL;
    if (buf) {
        m->buf = buf;
    } else {
        m->buf = calloc(1, size ? size : 1);
        m->dynamic = 0;
        if (!m->buf) {
            free(m);
            return NULL;
        }
    }
    m->cap = size;
    if (*mode == 'r')
        m->len = size;
    else if (*mode == 'a')
        m->len = m->pos = strnlen((char *)m->buf, size);
    else if (size)
        m->buf[0] = 0;
    return mem_file(m, ff);
}

FILE *open_memstream(char **bufp, size_t *sizep)
{
    struct memstream *m = calloc(1, sizeof *m);
    if (!m)
        return NULL;
    m->dynamic = 1;
    m->outp = bufp;
    m->outsize = sizep;
    m->cap = 64;
    m->buf = calloc(1, m->cap);
    if (!m->buf) {
        free(m);
        return NULL;
    }
    mem_publish(m);
    return mem_file(m, F_WRITE);
}

/* ───────────────────────── Geçici dosyalar, popen ───────────────────────── */

FILE *tmpfile(void)
{
    char path[] = "/tmp/tmpfile.XXXXXX";
    int fd = mkstemp(path);
    if (fd < 0)
        return NULL;
    unlink(path);
    FILE *f = fdopen(fd, "w+");
    if (!f)
        close(fd);
    return f;
}

char *tmpnam(char *s)
{
    static char buf[L_tmpnam];
    static unsigned counter;
    char *out = s ? s : buf;
    for (int tries = 0; tries < 1000; tries++) {
        unsigned r = arc4random();
        snprintf(out, L_tmpnam, "/tmp/tmp.%u.%x", getpid(), r ^ counter++);
        if (access(out, F_OK) != 0)
            return out;
    }
    return NULL;
}

char *tempnam(const char *dir, const char *prefix)
{
    char *p = malloc(PATH_MAX);
    if (!p)
        return NULL;
    if (!dir)
        dir = P_tmpdir;
    if (!prefix)
        prefix = "tmp";
    snprintf(p, PATH_MAX, "%s/%s.%x%x", dir, prefix, arc4random(), getpid());
    return p;
}

static int popen_close(FILE *f)
{
    int st;
    close(f->fd);
    while (waitpid(f->pid, &st, 0) < 0)
        if (errno != EINTR)
            return -1;
    return st;
}

FILE *popen(const char *cmd, const char *mode)
{
    int reading = *mode == 'r';
    if (!reading && *mode != 'w') {
        errno = EINVAL;
        return NULL;
    }
    int fds[2];
    if (pipe(fds))
        return NULL;
    int mine = reading ? fds[0] : fds[1];
    int theirs = reading ? fds[1] : fds[0];
    fcntl(mine, F_SETFD, FD_CLOEXEC);
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_adddup2(&fa, theirs, reading ? 1 : 0);
    posix_spawn_file_actions_addclose(&fa, theirs);
    char *argv[] = {"lsh", "-c", (char *)cmd, NULL};
    pid_t pid;
    int e = posix_spawn(&pid, "/bin/lsh", &fa, NULL, argv, environ);
    posix_spawn_file_actions_destroy(&fa);
    close(theirs);
    if (e) {
        close(mine);
        errno = e;
        return NULL;
    }
    FILE *f = new_file(mine, reading ? F_READ : F_WRITE);
    if (!f) {
        close(mine);
        return NULL;
    }
    f->pid = pid;
    f->seek = NULL;
    f->close = popen_close;
    return f;
}

int pclose(FILE *f)
{
    int r = fflush(f);
    int st = f->close(f);
    f->close = NULL;
    release(f);
    unlink_file(f);
    free(f);
    return st < 0 ? -1 : (r ? -1 : st);
}

/* ───────────────────────── printf/scanf sarmalayıcıları ───────────────────────── */

static void file_put(struct __sink *s, const char *p, size_t n)
{
    if (write_bytes(s->ctx, (const unsigned char *)p, n) != n)
        s->err = 1;
}

int vfprintf(FILE *restrict f, const char *restrict fmt, va_list ap)
{
    struct __sink s = {file_put, 0, f, 0};
    int n = __vformat(&s, fmt, ap);
    return s.err ? -1 : n;
}

int fprintf(FILE *restrict f, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(f, fmt, ap);
    va_end(ap);
    return n;
}

int vprintf(const char *restrict fmt, va_list ap)
{
    return vfprintf(stdout, fmt, ap);
}

int printf(const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(stdout, fmt, ap);
    va_end(ap);
    return n;
}

static void fd_put(struct __sink *s, const char *p, size_t n)
{
    int fd = (int)(intptr_t)s->ctx;
    while (n) {
        ssize_t r = write(fd, p, n);
        if (r <= 0) {
            s->err = 1;
            return;
        }
        p += r;
        n -= (size_t)r;
    }
}

int vdprintf(int fd, const char *restrict fmt, va_list ap)
{
    struct __sink s = {fd_put, 0, (void *)(intptr_t)fd, 0};
    int n = __vformat(&s, fmt, ap);
    return s.err ? -1 : n;
}

int dprintf(int fd, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vdprintf(fd, fmt, ap);
    va_end(ap);
    return n;
}

struct strbuf {
    char *p;
    size_t cap; /* NUL dahil */
    size_t len;
};

static void str_put(struct __sink *s, const char *p, size_t n)
{
    struct strbuf *b = s->ctx;
    if (b->cap && b->len < b->cap - 1) {
        size_t k = b->cap - 1 - b->len;
        if (k > n)
            k = n;
        memcpy(b->p + b->len, p, k);
        b->len += k;
    }
}

int vsnprintf(char *restrict str, size_t n, const char *restrict fmt, va_list ap)
{
    struct strbuf b = {str, n, 0};
    struct __sink s = {str_put, 0, &b, 0};
    int r = __vformat(&s, fmt, ap);
    if (n)
        str[b.len] = 0;
    return r;
}

int snprintf(char *restrict str, size_t n, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(str, n, fmt, ap);
    va_end(ap);
    return r;
}

int vsprintf(char *restrict str, const char *restrict fmt, va_list ap)
{
    return vsnprintf(str, INT_MAX, fmt, ap);
}

int sprintf(char *restrict str, const char *restrict fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(str, INT_MAX, fmt, ap);
    va_end(ap);
    return r;
}

static void dyn_put(struct __sink *s, const char *p, size_t n)
{
    struct strbuf *b = s->ctx;
    if (s->err)
        return;
    if (b->len + n + 1 > b->cap) {
        size_t nc = b->cap ? b->cap : 64;
        while (nc < b->len + n + 1)
            nc *= 2;
        char *q = realloc(b->p, nc);
        if (!q) {
            s->err = 1;
            return;
        }
        b->p = q;
        b->cap = nc;
    }
    memcpy(b->p + b->len, p, n);
    b->len += n;
}

int vasprintf(char **out, const char *fmt, va_list ap)
{
    struct strbuf b = {NULL, 0, 0};
    struct __sink s = {dyn_put, 0, &b, 0};
    int r = __vformat(&s, fmt, ap);
    dyn_put(&s, "", 0);
    if (s.err || !b.p) {
        free(b.p);
        *out = NULL;
        return -1;
    }
    b.p[b.len] = 0;
    *out = b.p;
    return r;
}

int asprintf(char **out, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int r = vasprintf(out, fmt, ap);
    va_end(ap);
    return r;
}

void perror(const char *s)
{
    int e = errno;
    if (s && *s)
        fprintf(stderr, "%s: %s\n", s, strerror(e));
    else
        fprintf(stderr, "%s\n", strerror(e));
}
