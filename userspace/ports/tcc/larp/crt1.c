/* tcc ile bağlanan programlar için başlangıç nesnesi. Asıl giriş noktası
 * (_start) libc.a içindedir; bu başvuru onun bağlanmasını sağlar. */
extern void _start(void);
void (*const __larp_entry)(void) = _start;
