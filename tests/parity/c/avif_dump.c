/* libavif decode dump for the AVIF writer oracle (CI only, docs/parity.md, "AVIF writer"): decodes
 * the one image of an AVIF file with libavif (v1.4.2, BSD-2-Clause) and dav1d, and writes to stdout
 * what a reader gets: the properties as text lines, then the raw bytes of the YUV planes, the
 * alpha plane, the ICC profile, Exif and XMP. A file and its rewrap by examples/avifw.rs must give
 * the same bytes.
 *
 *   avif-dump <in.avif>
 *
 * Exit status: 0 dumped; 3 libavif could not decode the file (the reason is on stderr); 4 the file
 * is not a single still image; 2 usage or I/O error.
 *
 * Transforms are printed, not applied: libavif exposes irot, imir and clap as properties.
 * "irot 0" is both no irot box and an irot box of angle 0, and "imir -1" is no imir box.
 */
#define _POSIX_C_SOURCE 200809L
#include <avif/avif.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_FILE ((uint64_t)512 << 20)

static uint8_t *read_file(const char *path, size_t *n)
{
    FILE *f = fopen(path, "rb");
    uint8_t *buf;
    long sz;
    if (!f) {
        return NULL;
    }
    if (fseek(f, 0, SEEK_END) != 0 || (sz = ftell(f)) < 0 || fseek(f, 0, SEEK_SET) != 0 ||
        (uint64_t)sz > MAX_FILE) {
        fclose(f);
        return NULL;
    }
    buf = (uint8_t *)malloc((size_t)sz + 1);
    if (!buf || fread(buf, 1, (size_t)sz, f) != (size_t)sz) {
        free(buf);
        fclose(f);
        return NULL;
    }
    fclose(f);
    *n = (size_t)sz;
    return buf;
}

/* h rows of w samples of `bytes` bytes each, without the row padding. */
static void plane(const uint8_t *p, uint32_t row_bytes, uint32_t w, uint32_t h, uint32_t bytes)
{
    uint32_t y;
    for (y = 0; y < h; y++) {
        fwrite(p + (size_t)y * row_bytes, 1, (size_t)w * bytes, stdout);
    }
}

static void blob(const char *label, const avifRWData *d)
{
    printf("%s %zu\n", label, d->size);
    if (d->size > 0 && d->data) {
        fwrite(d->data, 1, d->size, stdout);
    }
    fputc('\n', stdout);
}

int main(int argc, char **argv)
{
    size_t len = 0;
    uint8_t *data;
    avifDecoder *d;
    avifResult res;
    const avifImage *im;
    avifPixelFormatInfo info;
    uint32_t bytes, c;

    if (argc != 2) {
        fprintf(stderr, "usage: avif-dump <in.avif>\n");
        return 2;
    }
    data = read_file(argv[1], &len);
    if (!data) {
        fprintf(stderr, "avif-dump: cannot read %s\n", argv[1]);
        return 2;
    }
    d = avifDecoderCreate();
    if (!d) {
        free(data);
        return 2;
    }
    d->maxThreads = 1;
    d->strictFlags = AVIF_STRICT_DISABLED;
    res = avifDecoderSetIOMemory(d, data, len);
    if (res == AVIF_RESULT_OK) {
        res = avifDecoderParse(d);
    }
    if (res == AVIF_RESULT_OK && d->imageCount != 1) {
        fprintf(stderr, "avif-dump: %d images\n", d->imageCount);
        avifDecoderDestroy(d);
        free(data);
        return 4;
    }
    if (res == AVIF_RESULT_OK) {
        res = avifDecoderNextImage(d);
    }
    if (res != AVIF_RESULT_OK) {
        fprintf(stderr, "avif-dump: %s: %s\n", avifResultToString(res), d->diag.error);
        avifDecoderDestroy(d);
        free(data);
        return 3;
    }

    im = d->image;
    avifGetPixelFormatInfo(im->yuvFormat, &info);
    bytes = avifImageUsesU16(im) ? 2 : 1;
    printf("size %u %u depth %u yuv %d range %d\n", im->width, im->height, im->depth, (int)im->yuvFormat,
           (int)im->yuvRange);
    printf("cicp %u %u %u chroma-sample-position %d\n", (unsigned)im->colorPrimaries,
           (unsigned)im->transferCharacteristics, (unsigned)im->matrixCoefficients,
           (int)im->yuvChromaSamplePosition);
    printf("alpha %d range %d prem %d\n", im->alphaPlane ? 1 : 0, (int)im->alphaRange,
           im->alphaPremultiplied ? 1 : 0);
    printf("irot %d\n", (im->transformFlags & AVIF_TRANSFORM_IROT) ? (int)im->irot.angle : 0);
    printf("imir %d\n", (im->transformFlags & AVIF_TRANSFORM_IMIR) ? (int)im->imir.axis : -1);
    printf("clap %d\n", (im->transformFlags & AVIF_TRANSFORM_CLAP) ? 1 : 0);

    for (c = 0; c < (info.monochrome ? 1u : 3u); c++) {
        uint32_t w = im->width, h = im->height;
        if (c > 0) {
            w = (w + info.chromaShiftX) >> info.chromaShiftX;
            h = (h + info.chromaShiftY) >> info.chromaShiftY;
        }
        printf("plane %u %u %u\n", c, w, h);
        if (im->yuvPlanes[c]) {
            plane(im->yuvPlanes[c], im->yuvRowBytes[c], w, h, bytes);
        }
    }
    if (im->alphaPlane) {
        printf("alpha-plane %u %u\n", im->width, im->height);
        plane(im->alphaPlane, im->alphaRowBytes, im->width, im->height, bytes);
    }
    blob("icc", &im->icc);
    blob("exif", &im->exif);
    blob("xmp", &im->xmp);

    avifDecoderDestroy(d);
    free(data);
    return fflush(stdout) == 0 ? 0 : 2;
}
