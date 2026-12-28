// gzip for std::compress. Like TLS, zlib is loaded when a program first needs it.

// `z_stream` of zlib.h, which is the same in every version since 1.0.
typedef struct {
    const unsigned char *next_in; unsigned int avail_in; unsigned long total_in;
    unsigned char *next_out; unsigned int avail_out; unsigned long total_out;
    const char *msg; void *state; void *(*zalloc)(void *, unsigned int, unsigned int); void (*zfree)(void *, void *); void *opaque;
    int data_type; unsigned long adler, reserved;
} XenithZStream;
static struct {
    int loaded;
    int (*deflateInit2_)(XenithZStream *, int, int, int, int, int, const char *, int);
    int (*deflate)(XenithZStream *, int);
    int (*deflateEnd)(XenithZStream *);
    int (*inflateInit2_)(XenithZStream *, int, const char *, int);
    int (*inflate)(XenithZStream *, int);
    int (*inflateEnd)(XenithZStream *);
} xenith_zlib;
static int xenith_zlib_load(void) {
    if (xenith_zlib.loaded) return 1;
#if defined(__APPLE__)
    void *library = dlopen("/usr/lib/libz.1.dylib", RTLD_NOW | RTLD_LOCAL);
#else
    void *library = dlopen("libz.so.1", RTLD_NOW | RTLD_LOCAL);
#endif
    if (!library) return 0;
#define XENITH_ZLIB(name) (*(void **)&xenith_zlib.name = dlsym(library, #name))
    int complete = XENITH_ZLIB(deflateInit2_) && XENITH_ZLIB(deflate) && XENITH_ZLIB(deflateEnd) && XENITH_ZLIB(inflateInit2_) && XENITH_ZLIB(inflate) && XENITH_ZLIB(inflateEnd);
#undef XENITH_ZLIB
    if (!complete) { dlclose(library); return 0; }
    return xenith_zlib.loaded = 1;
}

// Runs on a helper thread, so it doesn't use the runtime. `limit` is how large the result may
// be. Afterwards `problem` is NULL, or says what is wrong.
typedef struct { unsigned char *data; int64_t length, limit; int packs; unsigned char *out; int64_t used; const char *problem; } XenithZip;
static void xenith_zip_run(void *raw) {
    XenithZip *it = raw; XenithZStream stream; memset(&stream, 0, sizeof(stream));
    int64_t room = it->packs ? it->length / 2 + 256 : it->length * 3 + 256; if (room > it->limit) room = it->limit;
    it->out = malloc((size_t)room + 1);
    // 15 is the usual window, and 16 more is gzip instead of zlib's own format.
    int started = it->packs ? xenith_zlib.deflateInit2_(&stream, 6, 8, 31, 8, 0, "1.2.11", (int)sizeof(stream)) : xenith_zlib.inflateInit2_(&stream, 31, "1.2.11", (int)sizeof(stream));
    if (!it->out || started) { if (!started) (it->packs ? xenith_zlib.deflateEnd : xenith_zlib.inflateEnd)(&stream); it->problem = "no memory left"; return; }
    stream.next_in = it->data; stream.avail_in = (unsigned int)it->length;
    for (;;) {
        stream.next_out = it->out + it->used; stream.avail_out = (unsigned int)(room + 1 - it->used);
        int result = it->packs ? xenith_zlib.deflate(&stream, 4) : xenith_zlib.inflate(&stream, 0);
        it->used = room + 1 - stream.avail_out;
        if (it->used > it->limit) { it->problem = "the data is larger than the limit"; break; }
        if (result == 1) {
            // More than one file in a row is allowed, and rare.
            if (stream.avail_in) it->problem = "there is something after the end of the data";
            break;
        }
        if (result && result != -5) { it->problem = "the data isn't gzip, or is damaged"; break; }
        if (stream.avail_out) { it->problem = "the data ends too early"; break; }
        room = room > it->limit / 2 ? it->limit : room * 2;
        unsigned char *more = realloc(it->out, (size_t)room + 1); if (!more) { it->problem = "no memory left"; break; }
        it->out = more;
    }
    (it->packs ? xenith_zlib.deflateEnd : xenith_zlib.inflateEnd)(&stream);
}
static void xenith_zip(XenithList *data, int64_t limit, int packs, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list; out[1] = (int64_t)(intptr_t)xenith_empty_text; out[2] = 0;
    XenithZip it = {data->data, data->length, limit, packs, NULL, 0, NULL};
    if (!xenith_zlib_load()) it.problem = "zlib is not on this system";
    else if (data->length > 1 << 30) it.problem = "the data is too large";
    else if (limit < 0) it.problem = "the limit is below zero";
    else if (data->length < 32768 && limit < 1 << 20) xenith_zip_run(&it);
    else {
        // A copy, because other tasks run in the meantime.
        if (!(it.data = malloc((size_t)data->length + 1))) { xenith_allocation_failure(); return; }
        memcpy(it.data, data->data, (size_t)data->length); xenith_blocking(xenith_zip_run, &it); free(it.data);
    }
    if (it.problem) { out[0] = (int64_t)(intptr_t)xenith_list_new(0, 1); xenith_host_text(out + 1, it.problem, (int64_t)strlen(it.problem)); }
    else out[0] = (int64_t)(intptr_t)xenith_bytes_new(it.out, it.used);
    free(it.out);
}
void xenith_host_compress_gzip(void *data, int64_t *out) { xenith_zip(data, (int64_t)1 << 31, 1, out); }
void xenith_host_compress_gunzip(void *data, int64_t limit, int64_t *out) { xenith_zip(data, limit, 0, out); }
