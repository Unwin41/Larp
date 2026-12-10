#ifndef _STDIO_H
#define _STDIO_H

#include <_larp.h>
#include <stdarg.h>
#include <sys/types.h>

typedef struct _FILE FILE;
typedef struct {
    long __pos;
} fpos_t;

#define BUFSIZ 8192
#define EOF (-1)
#define FOPEN_MAX 256
#define FILENAME_MAX 4096
#define L_tmpnam 32
#define TMP_MAX 238328
#define P_tmpdir "/tmp"

#define _IOFBF 0
#define _IOLBF 1
#define _IONBF 2

#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2

__BEGIN_DECLS

extern FILE *const stdin;
extern FILE *const stdout;
extern FILE *const stderr;
#define stdin stdin
#define stdout stdout
#define stderr stderr

FILE *fopen(const char *__restrict path, const char *__restrict mode);
FILE *fdopen(int fd, const char *mode);
FILE *freopen(const char *__restrict path, const char *__restrict mode, FILE *__restrict f);
FILE *fmemopen(void *__restrict buf, size_t size, const char *__restrict mode);
FILE *open_memstream(char **bufp, size_t *sizep);
FILE *tmpfile(void);
FILE *popen(const char *cmd, const char *mode);
int pclose(FILE *f);
int fclose(FILE *f);
int fflush(FILE *f);
int fileno(FILE *f);
void setbuf(FILE *__restrict f, char *__restrict buf);
int setvbuf(FILE *__restrict f, char *__restrict buf, int mode, size_t size);
void setlinebuf(FILE *f);

size_t fread(void *__restrict ptr, size_t size, size_t n, FILE *__restrict f);
size_t fwrite(const void *__restrict ptr, size_t size, size_t n, FILE *__restrict f);
int fgetc(FILE *f);
int getc(FILE *f);
int getchar(void);
int ungetc(int c, FILE *f);
char *fgets(char *__restrict s, int n, FILE *__restrict f);
ssize_t getline(char **__restrict line, size_t *__restrict n, FILE *__restrict f);
ssize_t getdelim(char **__restrict line, size_t *__restrict n, int delim, FILE *__restrict f);
int fputc(int c, FILE *f);
int putc(int c, FILE *f);
int putchar(int c);
int fputs(const char *__restrict s, FILE *__restrict f);
int puts(const char *s);
int getc_unlocked(FILE *f);
int getchar_unlocked(void);
int putc_unlocked(int c, FILE *f);
int putchar_unlocked(int c);

int fseek(FILE *f, long off, int whence);
int fseeko(FILE *f, off_t off, int whence);
long ftell(FILE *f);
off_t ftello(FILE *f);
void rewind(FILE *f);
int fgetpos(FILE *__restrict f, fpos_t *__restrict pos);
int fsetpos(FILE *f, const fpos_t *pos);
int feof(FILE *f);
int ferror(FILE *f);
void clearerr(FILE *f);
void flockfile(FILE *f);
void funlockfile(FILE *f);

int printf(const char *__restrict fmt, ...) __printflike(1, 2);
int fprintf(FILE *__restrict f, const char *__restrict fmt, ...) __printflike(2, 3);
int dprintf(int fd, const char *__restrict fmt, ...) __printflike(2, 3);
int sprintf(char *__restrict s, const char *__restrict fmt, ...) __printflike(2, 3);
int snprintf(char *__restrict s, size_t n, const char *__restrict fmt, ...) __printflike(3, 4);
int asprintf(char **s, const char *fmt, ...) __printflike(2, 3);
int vprintf(const char *__restrict fmt, va_list ap) __printflike(1, 0);
int vfprintf(FILE *__restrict f, const char *__restrict fmt, va_list ap) __printflike(2, 0);
int vdprintf(int fd, const char *__restrict fmt, va_list ap) __printflike(2, 0);
int vsprintf(char *__restrict s, const char *__restrict fmt, va_list ap) __printflike(2, 0);
int vsnprintf(char *__restrict s, size_t n, const char *__restrict fmt, va_list ap) __printflike(3, 0);
int vasprintf(char **s, const char *fmt, va_list ap) __printflike(2, 0);

int scanf(const char *__restrict fmt, ...) __scanflike(1, 2);
int fscanf(FILE *__restrict f, const char *__restrict fmt, ...) __scanflike(2, 3);
int sscanf(const char *__restrict s, const char *__restrict fmt, ...) __scanflike(2, 3);
int vscanf(const char *__restrict fmt, va_list ap) __scanflike(1, 0);
int vfscanf(FILE *__restrict f, const char *__restrict fmt, va_list ap) __scanflike(2, 0);
int vsscanf(const char *__restrict s, const char *__restrict fmt, va_list ap) __scanflike(2, 0);

void perror(const char *s);
int remove(const char *path);
int rename(const char *from, const char *to);
char *tmpnam(char *s);
char *tempnam(const char *dir, const char *prefix);

__END_DECLS

#endif
