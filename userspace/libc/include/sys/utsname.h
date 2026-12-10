#ifndef _SYS_UTSNAME_H
#define _SYS_UTSNAME_H

#include <_larp.h>

struct utsname {
    char sysname[65];
    char nodename[65];
    char release[65];
    char version[65];
    char machine[65];
};

__BEGIN_DECLS
int uname(struct utsname *u);
__END_DECLS

#endif
