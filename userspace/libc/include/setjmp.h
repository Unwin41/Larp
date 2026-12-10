#ifndef _SETJMP_H
#define _SETJMP_H

#include <_larp.h>

/* rbx, rbp, r12-r15, rsp, rip + sinyal maskesi */
typedef unsigned long jmp_buf[8];
typedef unsigned long sigjmp_buf[10];

__BEGIN_DECLS
int setjmp(jmp_buf env);
__noreturn void longjmp(jmp_buf env, int val);
int _setjmp(jmp_buf env);
__noreturn void _longjmp(jmp_buf env, int val);
int sigsetjmp(sigjmp_buf env, int savemask);
__noreturn void siglongjmp(sigjmp_buf env, int val);
__END_DECLS

#endif
