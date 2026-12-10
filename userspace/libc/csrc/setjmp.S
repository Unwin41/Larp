/* setjmp/longjmp: rbx, rbp, r12-r15, rsp, rip */
    .text
    .globl setjmp, _setjmp, longjmp, _longjmp, sigsetjmp, siglongjmp
    .type setjmp, @function
    .type _setjmp, @function
    .type longjmp, @function
    .type _longjmp, @function
    .type sigsetjmp, @function
    .type siglongjmp, @function
setjmp:
_setjmp:
    mov %rbx, 0(%rdi)
    mov %rbp, 8(%rdi)
    mov %r12, 16(%rdi)
    mov %r13, 24(%rdi)
    mov %r14, 32(%rdi)
    mov %r15, 40(%rdi)
    lea 8(%rsp), %rdx       /* çağıranın rsp'si (dönüş adresinden sonra) */
    mov %rdx, 48(%rdi)
    mov (%rsp), %rdx        /* dönüş adresi */
    mov %rdx, 56(%rdi)
    xor %eax, %eax
    ret
    .size setjmp, .-setjmp

longjmp:
_longjmp:
siglongjmp_regs:
    mov %esi, %eax
    test %eax, %eax
    jnz 1f
    inc %eax                /* longjmp(env, 0) → 1 döner */
1:
    mov 0(%rdi), %rbx
    mov 8(%rdi), %rbp
    mov 16(%rdi), %r12
    mov 24(%rdi), %r13
    mov 32(%rdi), %r14
    mov 40(%rdi), %r15
    mov 48(%rdi), %rsp
    jmp *56(%rdi)
    .size longjmp, .-longjmp

/* sigsetjmp(env, savemask): env[8] = savemask, env[9] = maske */
sigsetjmp:
    mov %esi, 64(%rdi)
    test %esi, %esi
    jz setjmp
    push %rdi
    lea 72(%rdi), %rdx      /* eski maske buraya */
    xor %esi, %esi          /* set = NULL */
    xor %edi, %edi          /* how = SIG_BLOCK */
    call sigprocmask
    pop %rdi
    jmp setjmp
    .size sigsetjmp, .-sigsetjmp

siglongjmp:
    cmpl $0, 64(%rdi)
    jz siglongjmp_regs
    push %rdi
    push %rsi
    sub $8, %rsp
    lea 72(%rdi), %rsi      /* set = kayıtlı maske */
    mov $2, %edi            /* SIG_SETMASK */
    xor %edx, %edx
    call sigprocmask
    add $8, %rsp
    pop %rsi
    pop %rdi
    jmp siglongjmp_regs
    .size siglongjmp, .-siglongjmp

    .section .note.GNU-stack,"",@progbits
