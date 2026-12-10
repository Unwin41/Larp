#ifndef _SYS_TYPES_H
#define _SYS_TYPES_H

#include <_larp.h>

#ifndef _SIZE_T_DEFINED_LARP
#define _SIZE_T_DEFINED_LARP
typedef __larp_size_t size_t;
#endif
typedef __larp_ssize_t ssize_t;
typedef long off_t;
typedef long off64_t;
typedef int pid_t;
typedef unsigned int uid_t;
typedef unsigned int gid_t;
typedef unsigned int mode_t;
typedef unsigned long ino_t;
typedef unsigned long dev_t;
typedef unsigned long nlink_t;
typedef long blksize_t;
typedef long blkcnt_t;
typedef long time_t;
typedef long suseconds_t;
typedef unsigned int useconds_t;
typedef long clock_t;
typedef int clockid_t;
typedef unsigned int id_t;
typedef long key_t;
typedef unsigned char u_char;
typedef unsigned short u_short;
typedef unsigned int u_int;
typedef unsigned long u_long;

#endif
