/* gzip'li WAD dosyaları: Larp'ın açılış görüntüsündeki Freedoom, yer tutmasın
 * diye sıkıştırılmıştır. Dosya açılırken tümüyle belleğe alınır. */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <larp/pencere.h>

#include "m_misc.h"
#include "w_file.h"
#include "w_file_larp.h"
#include "z_zone.h"

typedef struct
{
    wad_file_t wad;
    byte *data;
} gzip_wad_file_t;

static wad_file_t *W_Gzip_OpenFile(const char *path)
{
    gzip_wad_file_t *result;
    byte magic[2], *packed, *data = NULL;
    long len;
    size_t out;
    FILE *f = M_fopen(path, "rb");

    if (f == NULL)
        return NULL;
    if (fread(magic, 1, 2, f) != 2 || magic[0] != 0x1f || magic[1] != 0x8b)
    {
        fclose(f);
        return NULL;
    }
    len = M_FileLength(f);
    fseek(f, 0, SEEK_SET);
    packed = malloc(len);
    if (packed != NULL && fread(packed, 1, len, f) == (size_t) len)
        data = larp_gunzip(packed, len, &out);
    free(packed);
    fclose(f);
    if (data == NULL)
        return NULL;

    result = Z_Malloc(sizeof(gzip_wad_file_t), PU_STATIC, 0);
    result->wad.file_class = &gzip_wad_file;
    result->wad.mapped = NULL;
    result->wad.length = out;
    result->wad.path = M_StringDuplicate(path);
    result->data = data;
    return &result->wad;
}

static void W_Gzip_CloseFile(wad_file_t *wad)
{
    gzip_wad_file_t *w = (gzip_wad_file_t *) wad;

    free(w->data);
    Z_Free(w);
}

static size_t W_Gzip_Read(wad_file_t *wad, unsigned int offset, void *buffer, size_t len)
{
    if (offset >= wad->length)
        return 0;
    if (len > wad->length - offset)
        len = wad->length - offset;
    memcpy(buffer, ((gzip_wad_file_t *) wad)->data + offset, len);
    return len;
}

wad_file_class_t gzip_wad_file =
{
    W_Gzip_OpenFile,
    W_Gzip_CloseFile,
    W_Gzip_Read,
};
