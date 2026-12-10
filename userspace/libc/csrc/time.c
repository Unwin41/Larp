/* time.h: takvim dönüşümleri ve strftime. Saat dilimi /etc/timezone'daki
 * sabit fark (ör. +03:00); yaz saati yok. */
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

extern long __larp_tz_offset(void);

long timezone;
int daylight;
static char tzbuf[2][16] = {"UTC", "UTC"};
char *tzname[2] = {tzbuf[0], tzbuf[1]};

void tzset(void)
{
    long off = __larp_tz_offset();
    timezone = -off;
    daylight = 0;
    if (off == 0) {
        strcpy(tzbuf[0], "UTC");
    } else {
        long a = off < 0 ? -off : off;
        if (a % 3600)
            snprintf(tzbuf[0], sizeof tzbuf[0], "%c%02ld%02ld", off < 0 ? '-' : '+', a / 3600, a % 3600 / 60);
        else
            snprintf(tzbuf[0], sizeof tzbuf[0], "%c%02ld", off < 0 ? '-' : '+', a / 3600);
    }
    strcpy(tzbuf[1], tzbuf[0]);
}

/* 1970-01-01'den gün sayısı → (yıl, ay, gün) — H. Hinnant'ın algoritması */
static void civil_from_days(long z, long *y, int *m, int *d)
{
    z += 719468;
    long era = (z >= 0 ? z : z - 146096) / 146097;
    long doe = z - era * 146097;
    long yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    long yy = yoe + era * 400;
    long doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    long mp = (5 * doy + 2) / 153;
    *d = (int)(doy - (153 * mp + 2) / 5 + 1);
    *m = (int)(mp < 10 ? mp + 3 : mp - 9);
    *y = yy + (*m <= 2);
}

static long days_from_civil(long y, int m, int d)
{
    y -= m <= 2;
    long era = (y >= 0 ? y : y - 399) / 400;
    long yoe = y - era * 400;
    long doy = (153 * (m > 2 ? m - 3 : m + 9) + 2) / 5 + d - 1;
    long doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

static int is_leap(long y)
{
    return (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
}

static struct tm *to_tm(time_t t, long off, struct tm *out)
{
    t += off;
    long days = t / 86400;
    long secs = t % 86400;
    if (secs < 0) {
        secs += 86400;
        days--;
    }
    long y;
    int m, d;
    civil_from_days(days, &y, &m, &d);
    if (y - 1900 > 2147483647L || y - 1900 < -2147483647L) {
        errno = EOVERFLOW;
        return NULL;
    }
    out->tm_year = (int)(y - 1900);
    out->tm_mon = m - 1;
    out->tm_mday = d;
    out->tm_hour = (int)(secs / 3600);
    out->tm_min = (int)(secs % 3600 / 60);
    out->tm_sec = (int)(secs % 60);
    out->tm_wday = (int)((days % 7 + 11) % 7); /* 1970-01-01 Perşembe */
    out->tm_yday = (int)(days - days_from_civil(y, 1, 1));
    out->tm_isdst = 0;
    out->tm_gmtoff = off;
    out->tm_zone = off ? tzname[0] : "UTC";
    return out;
}

struct tm *gmtime_r(const time_t *restrict t, struct tm *restrict out)
{
    return to_tm(*t, 0, out);
}

struct tm *gmtime(const time_t *t)
{
    static struct tm tm;
    return gmtime_r(t, &tm);
}

struct tm *localtime_r(const time_t *restrict t, struct tm *restrict out)
{
    tzset();
    return to_tm(*t, __larp_tz_offset(), out);
}

struct tm *localtime(const time_t *t)
{
    static struct tm tm;
    return localtime_r(t, &tm);
}

/* Alanları normalleştirir ve UTC'ye göre zaman döndürür. */
time_t timegm(struct tm *tm)
{
    long y = tm->tm_year + 1900L;
    long mon = tm->tm_mon;
    y += mon / 12;
    mon %= 12;
    if (mon < 0) {
        mon += 12;
        y--;
    }
    long days = days_from_civil(y, (int)mon + 1, 1) + tm->tm_mday - 1;
    time_t t = (time_t)days * 86400 + (time_t)tm->tm_hour * 3600 + (time_t)tm->tm_min * 60 + tm->tm_sec;
    to_tm(t, 0, tm);
    return t;
}

time_t mktime(struct tm *tm)
{
    tzset();
    long off = __larp_tz_offset();
    struct tm tmp = *tm;
    time_t t = timegm(&tmp) - off;
    to_tm(t, off, tm);
    return t;
}

double difftime(time_t a, time_t b)
{
    return (double)(a - b);
}

static const char *wday_name[] = {"Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"};
static const char *mon_name[] = {"January", "February", "March", "April", "May", "June",
                                 "July", "August", "September", "October", "November", "December"};

char *asctime_r(const struct tm *restrict tm, char *restrict buf)
{
    snprintf(buf, 26, "%.3s %.3s%3d %.2d:%.2d:%.2d %d\n", wday_name[tm->tm_wday % 7], mon_name[tm->tm_mon % 12],
             tm->tm_mday, tm->tm_hour, tm->tm_min, tm->tm_sec, 1900 + tm->tm_year);
    return buf;
}

char *asctime(const struct tm *tm)
{
    static char buf[32];
    return asctime_r(tm, buf);
}

char *ctime_r(const time_t *t, char *buf)
{
    struct tm tm;
    return localtime_r(t, &tm) ? asctime_r(&tm, buf) : NULL;
}

char *ctime(const time_t *t)
{
    return asctime(localtime(t));
}

/* ISO 8601 hafta numarası ve hafta yılı */
static int iso_week(const struct tm *tm, long *year)
{
    long y = tm->tm_year + 1900L;
    int wday = (tm->tm_wday + 6) % 7; /* Pazartesi = 0 */
    int week = (tm->tm_yday - wday + 10) / 7;
    if (week < 1) {
        y--;
        int prev_days = 365 + is_leap(y);
        int pyday = tm->tm_yday + prev_days;
        week = (pyday - wday + 10) / 7;
    } else if (week == 53) {
        int days = 365 + is_leap(y);
        if (tm->tm_yday - wday + 3 >= days) {
            week = 1;
            y++;
        }
    }
    *year = y;
    return week;
}

size_t strftime(char *restrict s, size_t n, const char *restrict fmt, const struct tm *restrict tm)
{
    size_t len = 0;
    char tmp[64];
#define PUT(str)                                    \
    do {                                            \
        const char *_p = (str);                     \
        size_t _n = strlen(_p);                     \
        if (len + _n >= n)                          \
            return 0;                               \
        memcpy(s + len, _p, _n);                    \
        len += _n;                                  \
    } while (0)
    for (const char *p = fmt; *p; p++) {
        if (*p != '%') {
            if (len + 1 >= n)
                return 0;
            s[len++] = *p;
            continue;
        }
        p++;
        /* GNU/C99 değiştiricileri: E, O, - , _ , 0 (yoksayılır) */
        while (*p == 'E' || *p == 'O' || *p == '-' || *p == '_' || *p == '0' || *p == '^' || *p == '#')
            p++;
        if (!*p)
            break;
        long year = tm->tm_year + 1900L;
        int hour12 = tm->tm_hour % 12 ? tm->tm_hour % 12 : 12;
        switch (*p) {
        case 'a': snprintf(tmp, sizeof tmp, "%.3s", wday_name[tm->tm_wday % 7]); PUT(tmp); break;
        case 'A': PUT(wday_name[tm->tm_wday % 7]); break;
        case 'b':
        case 'h': snprintf(tmp, sizeof tmp, "%.3s", mon_name[tm->tm_mon % 12]); PUT(tmp); break;
        case 'B': PUT(mon_name[tm->tm_mon % 12]); break;
        case 'c':
            snprintf(tmp, sizeof tmp, "%.3s %.3s %2d %02d:%02d:%02d %ld", wday_name[tm->tm_wday % 7],
                     mon_name[tm->tm_mon % 12], tm->tm_mday, tm->tm_hour, tm->tm_min, tm->tm_sec, year);
            PUT(tmp);
            break;
        case 'C': snprintf(tmp, sizeof tmp, "%02ld", year / 100); PUT(tmp); break;
        case 'd': snprintf(tmp, sizeof tmp, "%02d", tm->tm_mday); PUT(tmp); break;
        case 'D':
            snprintf(tmp, sizeof tmp, "%02d/%02d/%02ld", tm->tm_mon + 1, tm->tm_mday, ((year % 100) + 100) % 100);
            PUT(tmp);
            break;
        case 'e': snprintf(tmp, sizeof tmp, "%2d", tm->tm_mday); PUT(tmp); break;
        case 'F': snprintf(tmp, sizeof tmp, "%04ld-%02d-%02d", year, tm->tm_mon + 1, tm->tm_mday); PUT(tmp); break;
        case 'g':
        case 'G': {
            long wy;
            iso_week(tm, &wy);
            if (*p == 'g')
                snprintf(tmp, sizeof tmp, "%02ld", ((wy % 100) + 100) % 100);
            else
                snprintf(tmp, sizeof tmp, "%ld", wy);
            PUT(tmp);
            break;
        }
        case 'H': snprintf(tmp, sizeof tmp, "%02d", tm->tm_hour); PUT(tmp); break;
        case 'I': snprintf(tmp, sizeof tmp, "%02d", hour12); PUT(tmp); break;
        case 'j': snprintf(tmp, sizeof tmp, "%03d", tm->tm_yday + 1); PUT(tmp); break;
        case 'k': snprintf(tmp, sizeof tmp, "%2d", tm->tm_hour); PUT(tmp); break;
        case 'l': snprintf(tmp, sizeof tmp, "%2d", hour12); PUT(tmp); break;
        case 'm': snprintf(tmp, sizeof tmp, "%02d", tm->tm_mon + 1); PUT(tmp); break;
        case 'M': snprintf(tmp, sizeof tmp, "%02d", tm->tm_min); PUT(tmp); break;
        case 'n': PUT("\n"); break;
        case 'p': PUT(tm->tm_hour < 12 ? "AM" : "PM"); break;
        case 'P': PUT(tm->tm_hour < 12 ? "am" : "pm"); break;
        case 'r':
            snprintf(tmp, sizeof tmp, "%02d:%02d:%02d %s", hour12, tm->tm_min, tm->tm_sec, tm->tm_hour < 12 ? "AM" : "PM");
            PUT(tmp);
            break;
        case 'R': snprintf(tmp, sizeof tmp, "%02d:%02d", tm->tm_hour, tm->tm_min); PUT(tmp); break;
        case 's': {
            struct tm c = *tm;
            snprintf(tmp, sizeof tmp, "%ld", (long)mktime(&c));
            PUT(tmp);
            break;
        }
        case 'S': snprintf(tmp, sizeof tmp, "%02d", tm->tm_sec); PUT(tmp); break;
        case 't': PUT("\t"); break;
        case 'T': snprintf(tmp, sizeof tmp, "%02d:%02d:%02d", tm->tm_hour, tm->tm_min, tm->tm_sec); PUT(tmp); break;
        case 'u': snprintf(tmp, sizeof tmp, "%d", tm->tm_wday ? tm->tm_wday : 7); PUT(tmp); break;
        case 'U': snprintf(tmp, sizeof tmp, "%02d", (tm->tm_yday + 7 - tm->tm_wday) / 7); PUT(tmp); break;
        case 'V': {
            long wy;
            snprintf(tmp, sizeof tmp, "%02d", iso_week(tm, &wy));
            PUT(tmp);
            break;
        }
        case 'w': snprintf(tmp, sizeof tmp, "%d", tm->tm_wday); PUT(tmp); break;
        case 'W': snprintf(tmp, sizeof tmp, "%02d", (tm->tm_yday + 7 - (tm->tm_wday + 6) % 7) / 7); PUT(tmp); break;
        case 'x':
            snprintf(tmp, sizeof tmp, "%02d/%02d/%02ld", tm->tm_mon + 1, tm->tm_mday, ((year % 100) + 100) % 100);
            PUT(tmp);
            break;
        case 'X': snprintf(tmp, sizeof tmp, "%02d:%02d:%02d", tm->tm_hour, tm->tm_min, tm->tm_sec); PUT(tmp); break;
        case 'y': snprintf(tmp, sizeof tmp, "%02ld", ((year % 100) + 100) % 100); PUT(tmp); break;
        case 'Y': snprintf(tmp, sizeof tmp, "%ld", year); PUT(tmp); break;
        case 'z': {
            long off = tm->tm_gmtoff;
            long a = off < 0 ? -off : off;
            snprintf(tmp, sizeof tmp, "%c%02ld%02ld", off < 0 ? '-' : '+', a / 3600, a % 3600 / 60);
            PUT(tmp);
            break;
        }
        case 'Z': PUT(tm->tm_zone ? tm->tm_zone : "UTC"); break;
        case '%': PUT("%"); break;
        default:
            tmp[0] = '%';
            tmp[1] = *p;
            tmp[2] = 0;
            PUT(tmp);
            break;
        }
    }
    if (len >= n)
        return 0;
    s[len] = 0;
    return len;
#undef PUT
}
