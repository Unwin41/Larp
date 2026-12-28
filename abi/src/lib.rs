//! Larp sistem çağrısı arayüzü.
//!
//! Çağrı kuralı (`syscall` komutu): `rax` = numara, argümanlar sırasıyla
//! `rdi, rsi, rdx, r10, r8, r9`; dönüş `rax`. Negatif dönüş değerleri `-errno`'dur.

#![no_std]

mod addr;
pub mod dil;

/// THREAD_EXIT bayrakları
pub mod thread {
    /// Başlatırken verilen adres sıfırlanmasın (bellek artık geçersiz).
    pub const NO_CLEAR: usize = 1;
}

pub mod syscall {
    pub const EXIT: usize = 0;
    pub const WRITE: usize = 1;
    pub const READ: usize = 2;
    pub const OPEN: usize = 3;
    pub const CLOSE: usize = 4;
    pub const SPAWN: usize = 5;
    pub const WAIT: usize = 6;
    pub const MMAP: usize = 7;
    pub const MUNMAP: usize = 8;
    pub const SLEEP: usize = 9;
    pub const GETPID: usize = 10;
    pub const CLOCK: usize = 11;
    pub const YIELD: usize = 12;
    pub const STAT: usize = 13;
    pub const FSTAT: usize = 14;
    pub const READDIR: usize = 15;
    pub const SEEK: usize = 16;
    pub const DUP2: usize = 17;
    pub const PIPE: usize = 18;
    pub const CHDIR: usize = 19;
    pub const GETCWD: usize = 20;
    pub const MKDIR: usize = 21;
    pub const UNLINK: usize = 22;
    pub const RENAME: usize = 23;
    pub const KILL: usize = 24;
    pub const IOCTL: usize = 25;
    pub const SYSINFO: usize = 26;
    pub const PROCLIST: usize = 27;
    pub const TRUNCATE: usize = 28;
    pub const POWER: usize = 29;
    pub const POLL: usize = 30;
    pub const FB_INFO: usize = 31;
    pub const FB_MAP: usize = 32;
    pub const GETPPID: usize = 33;
    /// mount(aygıt_ptr, aygıt_len, hedef_ptr, hedef_len)
    pub const MOUNT: usize = 34;
    pub const UMOUNT: usize = 35;
    pub const SYNC: usize = 36;
    /// statfs(yol_ptr, yol_len, *StatFs)
    pub const STATFS: usize = 37;
    /// Sözde terminal aç: a0 = *[u32; 2] (ana, uç)
    pub const OPENPTY: usize = 38;
    pub const SOCKET: usize = 40;
    pub const CONNECT: usize = 41;
    pub const BIND: usize = 42;
    pub const SENDTO: usize = 43;
    pub const RECVFROM: usize = 44;
    pub const NETINFO: usize = 45;
    pub const RESOLVE: usize = 46;
    pub const LISTEN: usize = 47;
    pub const ACCEPT: usize = 48;
    pub const SHUTDOWN: usize = 49;
    /// İş parçacığı: (giriş, yığın tepesi, argüman, çıkışta sıfırlanacak u32 adresi) → tid
    pub const THREAD_SPAWN: usize = 50;
    /// (kod, bırakılacak yığın adresi, uzunluğu, bayraklar) — dönmez; son iş parçacığıysa süreç biter
    pub const THREAD_EXIT: usize = 51;
    /// (adres, beklenen değer, zaman aşımı ms; 0 = sonsuz)
    pub const FUTEX_WAIT: usize = 52;
    /// (adres, en çok uyandırılacak) → uyandırılan sayısı
    pub const FUTEX_WAKE: usize = 53;
    pub const GETTID: usize = 54;
    /// (tür, kimlik, öncelik -20..19): tür 0 = süreç (tüm iş parçacıkları),
    /// 1 = iş parçacığı; kimlik 0 = kendisi
    pub const SET_PRIORITY: usize = 55;
    /// (tür, kimlik) → öncelik + 20
    pub const GET_PRIORITY: usize = 56;
    /// (sinyal, &SigAction yeni ya da 0, &mut SigAction eski ya da 0)
    pub const SIGACTION: usize = 57;
    /// (nasıl: 0 ekle / 1 çıkar / 2 ata, küme) → eski küme
    pub const SIGPROCMASK: usize = 58;
    /// İşleyiciden dönüş (yalnızca sinyal geri dönüş trambolininden)
    pub const SIGRETURN: usize = 59;
    /// (pid, pgid): pid 0 = kendisi, pgid 0 = pid
    pub const SETPGID: usize = 60;
    /// (pid) → pgid
    pub const GETPGID: usize = 61;
    /// (tid, sinyal): aynı süreçteki bir iş parçacığına
    pub const TKILL: usize = 62;
    /// () → bekleyen sinyal kümesi
    pub const SIGPENDING: usize = 63;
    /// (ms): ms sonra SIGALRM; 0 = iptal → kalan ms
    pub const ALARM: usize = 64;
    /// (&SpawnRequest) → pid: ortam değişkenleri, süreç grubu, sinyal sıfırlama
    pub const SPAWN_EX: usize = 65;
    /// (&SpawnRequest) → dönmez: süreç görüntüsünü yeni programla değiştirir
    /// (pid, açık dosyalar, çalışma dizini, süreç grubu korunur)
    pub const EXEC: usize = 66;
    /// (fd, konum, uzunluk, prot, map::*) → adres
    pub const MMAP_FILE: usize = 67;
    /// (adres, uzunluk, prot)
    pub const MPROTECT: usize = 68;
    /// (ad, ad_uzunluğu) → fd: adsız paylaşılan bellek dosyası
    pub const MEMFD_CREATE: usize = 69;
    /// (ad, ad_uzunluğu, shm::*) → fd: adlı paylaşılan bellek
    pub const SHM_OPEN: usize = 70;
    /// (ad, ad_uzunluğu)
    pub const SHM_UNLINK: usize = 71;
    /// (&mut Creds)
    pub const GETCREDS: usize = 72;
    /// (uid): kök her şeyi ayarlar; diğerleri yalnızca gerçek/etkin kimliğine
    pub const SETUID: usize = 73;
    pub const SETGID: usize = 74;
    /// (&[u32], adet): yalnızca kök
    pub const SETGROUPS: usize = 75;
    /// (yol, uzunluk, kip): sahibi ya da kök
    pub const CHMOD: usize = 76;
    /// (yol, uzunluk, uid, gid): yalnızca kök; `u32::MAX` = değiştirme
    pub const CHOWN: usize = 77;
    /// (hedef, uzunluk, bağ yolu, uzunluk): sembolik bağ oluşturur
    pub const SYMLINK: usize = 78;
    /// (yol, uzunluk, tampon, boyut) → hedefin uzunluğu
    pub const READLINK: usize = 79;
    /// (yol, uzunluk, *Stat): son bileşen bağsa bağın kendisi
    pub const LSTAT: usize = 80;
    /// (eski, uzunluk, yeni, uzunluk): sabit bağ
    pub const LINK: usize = 81;
    /// (yol, uzunluk, erişim, değişiklik): zaman damgaları (Unix sn; u64::MAX = şimdi)
    pub const UTIMES: usize = 82;
    /// (aygıt adı, uzunluk): bölüm tablosunu yeniden okur
    pub const RESCAN: usize = 83;
    /// swapon(yol, uzunluk): takas alanını etkinleştir (kök)
    pub const SWAPON: usize = 84;
    /// swapoff(yol, uzunluk): takas alanını kapat (kök)
    pub const SWAPOFF: usize = 85;
    /// settime(unix_ns, bayraklar): sistem saatini ayarla (kök).
    /// Bayrak 1: donanım saatine (RTC) de yaz.
    pub const SETTIME: usize = 86;
    /// (ad, uzunluk) → dinleyici: yerel soket adını dinle
    pub const LOCAL_LISTEN: usize = 87;
    /// (ad, uzunluk) → bağlı uç
    pub const LOCAL_CONNECT: usize = 88;
    /// (dinleyici, engellemesiz) → bağlı uç
    pub const LOCAL_ACCEPT: usize = 89;
    /// (uç, tanımlayıcı): açık dosyayı karşı uca gönder
    pub const LOCAL_SENDFD: usize = 90;
    /// (uç) → gönderilmiş tanımlayıcı (yoksa EAGAIN)
    pub const LOCAL_RECVFD: usize = 91;
    /// (uç) → bağlanan sürecin kimliği (kabul edilen uçta)
    pub const LOCAL_PEER: usize = 92;
    /// (arayüz, kip: 0 sabit / 1 DHCP, &net::NetConf): ağ ayarı; yalnızca kök
    pub const NETCONF: usize = 93;
}

/// Sinyaller (numaralar Linux/x86-64 ile aynı).
pub mod signal {
    pub const SIGHUP: u32 = 1;
    pub const SIGINT: u32 = 2;
    pub const SIGQUIT: u32 = 3;
    pub const SIGILL: u32 = 4;
    pub const SIGTRAP: u32 = 5;
    pub const SIGABRT: u32 = 6;
    pub const SIGBUS: u32 = 7;
    pub const SIGFPE: u32 = 8;
    pub const SIGKILL: u32 = 9;
    pub const SIGUSR1: u32 = 10;
    pub const SIGSEGV: u32 = 11;
    pub const SIGUSR2: u32 = 12;
    pub const SIGPIPE: u32 = 13;
    pub const SIGALRM: u32 = 14;
    pub const SIGTERM: u32 = 15;
    pub const SIGCHLD: u32 = 17;
    pub const SIGCONT: u32 = 18;
    pub const SIGSTOP: u32 = 19;
    pub const SIGTSTP: u32 = 20;
    pub const SIGTTIN: u32 = 21;
    pub const SIGTTOU: u32 = 22;
    pub const SIGURG: u32 = 23;
    pub const SIGWINCH: u32 = 28;
    pub const SIGSYS: u32 = 31;
    /// Geçerli sinyaller 1..=NSIG-1
    pub const NSIG: u32 = 32;

    /// İşleyici değerleri
    pub const SIG_DFL: u64 = 0;
    pub const SIG_IGN: u64 = 1;

    /// `SigAction::flags`
    /// Kesilen sistem çağrısı işleyiciden sonra yeniden başlatılsın.
    pub const SA_RESTART: u64 = 1 << 0;
    /// İşleyici çalışırken aynı sinyal engellenmesin.
    pub const SA_NODEFER: u64 = 1 << 1;
    /// İşleyici bir kez çalışınca varsayılana dönsün.
    pub const SA_RESETHAND: u64 = 1 << 2;

    /// `SIGPROCMASK` işlemleri
    pub const SIG_BLOCK: usize = 0;
    pub const SIG_UNBLOCK: usize = 1;
    pub const SIG_SETMASK: usize = 2;

    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct SigAction {
        /// `SIG_DFL`, `SIG_IGN` ya da `extern "C" fn(sinyal, adres)` adresi
        pub handler: u64,
        pub flags: u64,
        /// İşleyici çalışırken ek olarak engellenecek sinyaller
        pub mask: u64,
        /// İşleyici dönünce çağrılacak geri dönüş trambolini (SIGRETURN yapar)
        pub restorer: u64,
    }

    /// `WAIT` bayrakları: hemen dön / durdurulan alt süreçleri de bildir
    pub const WNOHANG: usize = 1;
    pub const WUNTRACED: usize = 2;

    pub fn name(sig: u32) -> &'static str {
        match sig {
            SIGHUP => "SIGHUP",
            SIGINT => "SIGINT",
            SIGQUIT => "SIGQUIT",
            SIGILL => "SIGILL",
            SIGTRAP => "SIGTRAP",
            SIGABRT => "SIGABRT",
            SIGBUS => "SIGBUS",
            SIGFPE => "SIGFPE",
            SIGKILL => "SIGKILL",
            SIGUSR1 => "SIGUSR1",
            SIGSEGV => "SIGSEGV",
            SIGUSR2 => "SIGUSR2",
            SIGPIPE => "SIGPIPE",
            SIGALRM => "SIGALRM",
            SIGTERM => "SIGTERM",
            SIGCHLD => "SIGCHLD",
            SIGCONT => "SIGCONT",
            SIGSTOP => "SIGSTOP",
            SIGTSTP => "SIGTSTP",
            SIGTTIN => "SIGTTIN",
            SIGTTOU => "SIGTTOU",
            SIGURG => "SIGURG",
            SIGWINCH => "SIGWINCH",
            SIGSYS => "SIGSYS",
            _ => "?",
        }
    }

    /// "INT", "SIGINT" ya da "2" → 2
    pub fn parse(s: &str) -> Option<u32> {
        if let Ok(n) = s.parse::<u32>() {
            return (n < NSIG).then_some(n);
        }
        let up = s.trim_start_matches("SIG");
        (1..NSIG).find(|&n| name(n).trim_start_matches("SIG").eq_ignore_ascii_case(up))
    }

    /// Kullanıcıya gösterilecek açıklama
    pub fn describe(sig: u32) -> &'static str {
        match sig {
            SIGHUP => crate::dil!("bağlantı kesildi", "hung up"),
            SIGINT => crate::dil!("kesildi", "interrupted"),
            SIGQUIT => crate::dil!("çıkış", "quit"),
            SIGILL => crate::dil!("geçersiz komut", "illegal instruction"),
            SIGTRAP => crate::dil!("kesme noktası", "breakpoint"),
            SIGABRT => crate::dil!("iptal edildi", "aborted"),
            SIGBUS => crate::dil!("veriyolu hatası", "bus error"),
            SIGFPE => crate::dil!("aritmetik hata", "arithmetic error"),
            SIGKILL => crate::dil!("öldürüldü", "killed"),
            SIGSEGV => crate::dil!("bellek hatası", "segmentation fault"),
            SIGPIPE => crate::dil!("kırık boru", "broken pipe"),
            SIGALRM => "alarm",
            SIGTERM => crate::dil!("sonlandırıldı", "terminated"),
            SIGUSR1 => crate::dil!("kullanıcı sinyali 1", "user signal 1"),
            SIGUSR2 => crate::dil!("kullanıcı sinyali 2", "user signal 2"),
            SIGCHLD => crate::dil!("alt süreç durumu değişti", "child status changed"),
            SIGCONT => crate::dil!("sürdürüldü", "continued"),
            SIGSTOP => crate::dil!("durduruldu (engellenemez)", "stopped (cannot be blocked)"),
            SIGTSTP => crate::dil!("durduruldu (Ctrl+Z)", "stopped (Ctrl+Z)"),
            SIGTTIN => crate::dil!("arka planda terminal okuması", "background terminal read"),
            SIGTTOU => crate::dil!("arka planda terminal yazması", "background terminal write"),
            SIGURG => crate::dil!("acil veri", "urgent data"),
            SIGWINCH => crate::dil!("pencere boyutu değişti", "window size changed"),
            SIGSYS => crate::dil!("geçersiz sistem çağrısı", "bad system call"),
            _ => crate::dil!("sinyal", "signal"),
        }
    }
}

/// Hata kodları (POSIX değerleriyle uyumlu).
pub mod errno {
    pub const EPERM: isize = 1;
    pub const ENOENT: isize = 2;
    pub const ESRCH: isize = 3;
    pub const EINTR: isize = 4;
    pub const EIO: isize = 5;
    pub const E2BIG: isize = 7;
    pub const ENOEXEC: isize = 8;
    pub const EBADF: isize = 9;
    pub const ECHILD: isize = 10;
    pub const EAGAIN: isize = 11;
    pub const ENOMEM: isize = 12;
    pub const EACCES: isize = 13;
    pub const EFAULT: isize = 14;
    pub const EBUSY: isize = 16;
    pub const EEXIST: isize = 17;
    pub const EXDEV: isize = 18;
    pub const ENODEV: isize = 19;
    pub const ENOTDIR: isize = 20;
    pub const EISDIR: isize = 21;
    pub const EINVAL: isize = 22;
    pub const EMFILE: isize = 24;
    pub const ENOTTY: isize = 25;
    pub const ETXTBSY: isize = 26;
    pub const EFBIG: isize = 27;
    pub const ENOSPC: isize = 28;
    pub const ESPIPE: isize = 29;
    pub const EROFS: isize = 30;
    pub const EMLINK: isize = 31;
    pub const EPIPE: isize = 32;
    pub const ERANGE: isize = 34;
    pub const ENAMETOOLONG: isize = 36;
    pub const ENOSYS: isize = 38;
    pub const EDOM: isize = 33;
    pub const EILSEQ: isize = 84;
    pub const ENOTSUP: isize = 95;
    pub const ENOTEMPTY: isize = 39;
    pub const ELOOP: isize = 40;
    pub const EMSGSIZE: isize = 90;
    pub const ENOTCONN: isize = 107;
    pub const ETIMEDOUT: isize = 110;
    pub const ECONNREFUSED: isize = 111;
    pub const EHOSTUNREACH: isize = 113;
    pub const EADDRINUSE: isize = 98;
    pub const ENOTSOCK: isize = 88;
    pub const ECONNRESET: isize = 104;
    pub const ENETUNREACH: isize = 101;

    /// Hata kodunun Türkçe açıklaması.
    pub fn describe(e: isize) -> &'static str {
        match e.abs() {
            EPERM => crate::dil!("işlem izni yok", "operation not permitted"),
            EACCES => crate::dil!("erişim reddedildi", "permission denied"),
            ENOENT => crate::dil!("böyle bir dosya ya da dizin yok", "no such file or directory"),
            ESRCH => crate::dil!("böyle bir süreç yok", "no such process"),
            EINTR => crate::dil!("kesintiye uğradı", "interrupted"),
            EIO => crate::dil!("giriş/çıkış hatası", "input/output error"),
            E2BIG => crate::dil!("argüman listesi çok uzun", "argument list too long"),
            ENOEXEC => crate::dil!("çalıştırılabilir biçim hatası", "exec format error"),
            EBADF => crate::dil!("geçersiz dosya tanımlayıcı", "bad file descriptor"),
            ECHILD => crate::dil!("alt süreç yok", "no child process"),
            EAGAIN => crate::dil!("kaynak geçici olarak kullanılamıyor", "resource temporarily unavailable"),
            ENOMEM => crate::dil!("bellek yetersiz", "out of memory"),
            EFAULT => crate::dil!("geçersiz adres", "bad address"),
            EBUSY => crate::dil!("aygıt ya da kaynak meşgul", "device or resource busy"),
            EEXIST => crate::dil!("dosya zaten var", "file already exists"),
            EXDEV => crate::dil!("farklı dosya sistemleri arasında bağlantı", "link across file systems"),
            ENODEV => crate::dil!("böyle bir aygıt yok", "no such device"),
            ENOTDIR => crate::dil!("bir dizin değil", "not a directory"),
            EISDIR => crate::dil!("bir dizin", "is a directory"),
            EINVAL => crate::dil!("geçersiz argüman", "invalid argument"),
            EMFILE => crate::dil!("çok fazla açık dosya", "too many open files"),
            ENOTTY => crate::dil!("uygun olmayan aygıt denetimi", "inappropriate device control"),
            EFBIG => crate::dil!("dosya çok büyük", "file too large"),
            ENOSPC => crate::dil!("aygıtta boş alan yok", "no space left on device"),
            ESPIPE => crate::dil!("geçersiz konumlama", "invalid seek"),
            EROFS => crate::dil!("salt okunur dosya sistemi", "read-only file system"),
            EMLINK => crate::dil!("çok fazla bağ", "too many links"),
            ETXTBSY => crate::dil!("dosya kullanımda (takas)", "file in use (swap)"),
            EPIPE => crate::dil!("kırık boru", "broken pipe"),
            ERANGE => crate::dil!("sonuç çok büyük", "result too large"),
            ENAMETOOLONG => crate::dil!("dosya adı çok uzun", "file name too long"),
            ENOSYS => crate::dil!("sistem çağrısı desteklenmiyor", "system call not supported"),
            ENOTEMPTY => crate::dil!("dizin boş değil", "directory not empty"),
            ELOOP => crate::dil!("çok fazla yönlendirme", "too many redirects"),
            EMSGSIZE => crate::dil!("ileti çok uzun", "message too long"),
            ENOTCONN => crate::dil!("bağlantı yok", "not connected"),
            ETIMEDOUT => crate::dil!("zaman aşımı", "timed out"),
            ECONNREFUSED => crate::dil!("bağlantı reddedildi", "connection refused"),
            EHOSTUNREACH => crate::dil!("sunucuya ulaşılamıyor", "host unreachable"),
            EADDRINUSE => crate::dil!("adres kullanımda", "address in use"),
            ENOTSOCK => crate::dil!("soket değil", "not a socket"),
            ECONNRESET => crate::dil!("bağlantı karşı taraftan kapatıldı", "connection reset by peer"),
            ENETUNREACH => crate::dil!("ağa ulaşılamıyor", "network unreachable"),
            _ => crate::dil!("bilinmeyen hata", "unknown error"),
        }
    }
}

/// `open` bayrakları.
pub mod open {
    pub const READ: usize = 1 << 0;
    pub const WRITE: usize = 1 << 1;
    pub const CREATE: usize = 1 << 2;
    pub const TRUNCATE: usize = 1 << 3;
    pub const APPEND: usize = 1 << 4;
    pub const EXCLUSIVE: usize = 1 << 5;
    pub const DIRECTORY: usize = 1 << 6;
    pub const NONBLOCK: usize = 1 << 7;
    /// `CREATE` ile: yeni dosya yalnızca sahibine açık (0600) doğar
    pub const PRIVATE: usize = 1 << 8;
}

pub mod seek {
    pub const SET: usize = 0;
    pub const CUR: usize = 1;
    pub const END: usize = 2;
}

/// `mmap` koruma bayrakları.
pub mod prot {
    pub const READ: usize = 1;
    pub const WRITE: usize = 2;
    pub const EXEC: usize = 4;
}

/// `MMAP_FILE` bayrakları
pub mod map {
    /// Değişiklikler nesneyi eşleyen herkese görünür (yalnızca memfd/shm)
    pub const SHARED: usize = 1;
    /// Sürece özel kopya
    pub const PRIVATE: usize = 2;
}

/// `SHM_OPEN` bayrakları
pub mod shm {
    pub const CREATE: usize = 1;
    pub const EXCL: usize = 2;
}

/// Program başlatma (`SPAWN_EX`, `EXEC`)
pub mod spawn {
    /// `pgid` alanı: ebeveynin grubunda kal
    pub const PGID_INHERIT: i64 = -1;
    /// `pgid` alanı: kendi pid'iyle yeni grup kur
    pub const PGID_NEW: i64 = 0;

    /// Ebeveynden devralınan "yoksay" sinyal eylemlerini ve engel maskesini sıfırla
    pub const RESET_SIGNALS: u64 = 1 << 0;
    /// Alt sürecin grubunu, standart girişi olan terminalin ön planı yap
    pub const FOREGROUND: u64 = 1 << 1;

    /// Argümanlar ve ortam NUL ile ayrılmış tek bir arabellekte verilir;
    /// `args_len` 0 ise argv = [yol]. `fds`: (alt fd, üst fd) u32 çiftleri;
    /// `fd_count` 0 ise 0-2 devralınır (EXEC'te dosyalar her zaman korunur).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct SpawnRequest {
        pub path: u64,
        pub path_len: u64,
        pub args: u64,
        pub args_len: u64,
        pub env: u64,
        pub env_len: u64,
        pub fds: u64,
        pub fd_count: u64,
        pub pgid: i64,
        pub flags: u64,
    }
}

/// `ioctl` komutları.
pub mod ioctl {
    /// Terminal modunu ayarla (arg: `TTY_MODE_*` bitleri).
    pub const TTY_SET_MODE: usize = 0x5401;
    pub const TTY_GET_MODE: usize = 0x5402;
    /// Terminal boyutu: dönüş = (sütun << 16) | satır.
    pub const TTY_GET_SIZE: usize = 0x5403;
    /// Ön plandaki süreci ayarla (Ctrl+C hedefi).
    pub const TTY_SET_FOREGROUND: usize = 0x5404;
    /// Klavye düzeni: 0 = Türkçe Q, 1 = ABD.
    pub const KBD_SET_LAYOUT: usize = 0x4B01;
    pub const KBD_GET_LAYOUT: usize = 0x4B02;
    /// Konsolu (metin) duraklat/devam ettir: grafik arayüz ekranı devralırken.
    pub const CONSOLE_SET_ACTIVE: usize = 0x4301;
    /// Sözde terminalin boyutunu ayarla (ana uçta; arg: (sütun << 16) | satır).
    pub const TTY_SET_SIZE: usize = 0x5405;
    /// /dev/input: klavyeyi devral (1) ya da bırak (0).
    pub const INPUT_GRAB: usize = 0x4901;
    /// /dev/dsp: ses düzeyi (0-100) ayarla / oku.
    pub const SOUND_SET_VOLUME: usize = 0x5301;
    pub const SOUND_GET_VOLUME: usize = 0x5302;
    /// /dev/dsp: bu sürecin yazdığı ses çalınana dek bekle.
    pub const SOUND_DRAIN: usize = 0x5303;
    /// /dev/dsp: çalınmayı bekleyen veri (bayt).
    pub const SOUND_PENDING: usize = 0x5304;

    pub const TTY_MODE_ECHO: usize = 1 << 0;
    pub const TTY_MODE_CANONICAL: usize = 1 << 1;
    pub const TTY_MODE_SIGNALS: usize = 1 << 2;
}

/// /dev/input olay türleri
pub const INPUT_KEY: u8 = 1;
pub const INPUT_MOUSE: u8 = 2;

/// Değiştirici tuş bitleri (`InputEvent::mods`)
pub mod input_mods {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    pub const ALTGR: u8 = 8;
    pub const CAPS: u8 = 16;
    pub const SUPER: u8 = 32;
}

/// /dev/input'tan okunan olay.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InputEvent {
    /// `INPUT_KEY` ya da `INPUT_MOUSE`
    pub kind: u8,
    /// Tuş basıldı mı
    pub pressed: u8,
    /// Fare düğmeleri (bit0 sol, bit1 sağ, bit2 orta)
    pub buttons: u8,
    /// `input_mods` bitleri
    pub mods: u8,
    /// Tuş kodu: PS/2 set-1 tarama kodu, E0 önekliler için `0x100 |` kod
    pub code: u16,
    pub _pad: u16,
    /// Tuşun ürettiği karakter (Unicode), yoksa 0
    pub ch: u32,
    pub dx: i32,
    /// Aşağı doğru pozitif
    pub dy: i32,
    pub wheel: i32,
}

pub mod power {
    pub const SHUTDOWN: usize = 0;
    pub const REBOOT: usize = 1;
}

pub mod clock {
    /// Açılıştan beri nanosaniye.
    pub const MONOTONIC: usize = 0;
    /// Unix zamanı (saniye).
    pub const REALTIME: usize = 1;
    /// Unix zamanı (nanosaniye; açılıştaki RTC saniyesine göre).
    pub const REALTIME_NS: usize = 2;
}

/// Dosya türü.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    File = 1,
    Directory = 2,
    CharDevice = 3,
    BlockDevice = 4,
    Pipe = 5,
    Socket = 6,
    Symlink = 7,
}

impl FileType {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => FileType::File,
            2 => FileType::Directory,
            3 => FileType::CharDevice,
            4 => FileType::BlockDevice,
            5 => FileType::Pipe,
            6 => FileType::Socket,
            7 => FileType::Symlink,
            _ => return None,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub kind: u8,
    pub _pad: [u8; 7],
    pub size: u64,
    pub inode: u64,
    /// İzin bitleri (0o7777: setuid, setgid, yapışkan, rwx×3)
    pub mode: u32,
    pub nlink: u32,
    /// Unix zamanı (saniye)
    pub mtime: u64,
    pub ctime: u64,
    pub blocks: u64,
    pub uid: u32,
    pub gid: u32,
}

/// Kip bitleri
pub mod mode {
    pub const SETUID: u32 = 0o4000;
    pub const SETGID: u32 = 0o2000;
    /// Dizinde: yalnızca sahibi silebilir (/tmp)
    pub const STICKY: u32 = 0o1000;
    pub const ALL: u32 = 0o7777;
    pub const R: u32 = 4;
    pub const W: u32 = 2;
    pub const X: u32 = 1;
}

/// Süreç kimlikleri
pub const NGROUPS: usize = 16;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Creds {
    /// Gerçek kullanıcı (kim başlattı)
    pub uid: u32,
    /// Etkin kullanıcı (izin denetimi; setuid programlarda dosya sahibi)
    pub euid: u32,
    pub gid: u32,
    pub egid: u32,
    pub ngroups: u32,
    pub groups: [u32; NGROUPS],
}

impl Creds {
    pub const ROOT: Creds = Creds { uid: 0, euid: 0, gid: 0, egid: 0, ngroups: 0, groups: [0; NGROUPS] };

    pub fn is_root(&self) -> bool {
        self.euid == 0
    }

    pub fn in_group(&self, gid: u32) -> bool {
        self.egid == gid || self.groups[..(self.ngroups as usize).min(NGROUPS)].contains(&gid)
    }

    /// `kip` izinleri bu kimliğe `want` (R/W/X birleşimi) erişimini veriyor mu?
    /// Kök her şeyi okur/yazar; çalıştırmak için en az bir x biti gerekir
    /// (dizinlerde gerekmez).
    pub fn may(&self, mode: u32, uid: u32, gid: u32, want: u32, is_dir: bool) -> bool {
        if self.euid == 0 {
            return want & mode::X == 0 || is_dir || mode & 0o111 != 0;
        }
        let bits = if self.euid == uid {
            (mode >> 6) & 7
        } else if self.in_group(gid) {
            (mode >> 3) & 7
        } else {
            mode & 7
        };
        bits & want == want
    }
}

/// `readdir` her girdiyi bu başlık + ad baytları olarak yazar (8 bayt hizalı).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DirEntryHeader {
    /// Başlık + ad + dolgu toplam uzunluğu.
    pub rec_len: u16,
    pub name_len: u16,
    pub kind: u8,
    pub _pad: [u8; 3],
    pub inode: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SysInfo {
    pub uptime_ns: u64,
    pub total_memory: u64,
    pub free_memory: u64,
    pub heap_used: u64,
    pub cpu_count: u32,
    pub process_count: u32,
    pub thread_count: u32,
    pub _pad: u32,
    pub cpu_busy_ticks: u64,
    pub cpu_total_ticks: u64,
    pub kernel_version: [u8; 16],
    pub cpu_brand: [u8; 48],
    /// Dosya sayfa önbelleğinin kapladığı bellek (gerektiğinde bırakılır)
    pub cache_memory: u64,
    /// Takas alanlarının toplam ve boş boyutu
    pub swap_total: u64,
    pub swap_free: u64,
}

impl Default for SysInfo {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}

/// `proclist` her süreç için bu kaydı yazar.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub threads: u32,
    pub state: u8,
    pub _pad: [u8; 3],
    /// Toplam işlemci süresi (ms)
    pub cpu_ticks: u64,
    pub memory: u64,
    pub name: [u8; 32],
    /// Etkin kullanıcı
    pub uid: u32,
    pub pgid: u32,
}

impl Default for ProcInfo {
    fn default() -> Self {
        Self { pid: 0, ppid: 0, threads: 0, state: 0, _pad: [0; 3], cpu_ticks: 0, memory: 0, name: [0; 32], uid: 0, pgid: 0 }
    }
}

/// Dosya sistemi bilgisi (`statfs`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StatFs {
    pub total: u64,
    pub free: u64,
    pub fs_name: [u8; 16],
    pub source: [u8; 32],
    pub mount_point: [u8; 64],
}

impl Default for StatFs {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}

/// `poll` için tanımlayıcı.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PollFd {
    pub fd: i32,
    /// İstenen olaylar (POLL_*)
    pub events: u16,
    /// Gerçekleşen olaylar
    pub revents: u16,
}

pub const POLL_IN: u16 = 1;
pub const POLL_OUT: u16 = 4;
pub const POLL_HUP: u16 = 16;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FbInfo {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
    pub red_shift: u8,
    pub green_shift: u8,
    pub blue_shift: u8,
    pub _pad: u8,
}

/// Ağ soket türleri.
pub mod net {
    pub const SOCK_UDP: usize = 1;
    pub const SOCK_TCP: usize = 2;
    pub const SOCK_ICMP: usize = 3;

    pub use super::addr::{Addr, HostPort, parse_v4};

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct SockAddr {
        pub ip: Addr,
        pub port: u16,
        pub _pad: u16,
    }

    /// NETCONF ile verilen sabit IPv4 ayarı
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct NetConf {
        pub ip: [u8; 4],
        pub netmask: [u8; 4],
        pub gateway: [u8; 4],
        pub dns: [u8; 4],
    }

    /// Arayüzün bir IPv6 adresi
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Addr6 {
        pub addr: Addr,
        pub prefix: u8,
        /// 0: boş yer, 1: denetleniyor (başkası kullanıyor mu), 2: kullanımda, 3: çakıştı
        pub state: u8,
    }

    /// `resolve` seçeneği: IPv6 bağlantısı olmasa da IPv6 adreslerini sor
    pub const RESOLVE_ALL: usize = 1;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct NetInfo {
        pub up: u8,
        pub _pad: [u8; 1],
        pub mac: [u8; 6],
        pub ip: [u8; 4],
        pub netmask: [u8; 4],
        pub gateway: [u8; 4],
        pub dns: [u8; 4],
        pub addr6: [Addr6; 4],
        pub gateway6: Addr,
        pub dns6: Addr,
        pub rx_packets: u64,
        pub tx_packets: u64,
        pub rx_bytes: u64,
        pub tx_bytes: u64,
    }
}
