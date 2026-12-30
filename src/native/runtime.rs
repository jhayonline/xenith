use super::NativeError;
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

/// The native runtime is deliberately C ABI only: generated objects can link
/// with a normal host C compiler without a separate runtime installation.
const SOURCE: &str = concat!(
    r#"#include <stdio.h>
#include <sqlite3.h>
#pragma weak sqlite3_open
#pragma weak sqlite3_close
#pragma weak sqlite3_errmsg
#pragma weak sqlite3_exec
#pragma weak sqlite3_free
#pragma weak sqlite3_get_table
#pragma weak sqlite3_free_table
#pragma weak sqlite3_last_insert_rowid
#pragma weak sqlite3_prepare_v2
#pragma weak sqlite3_bind_int64
#pragma weak sqlite3_bind_double
#pragma weak sqlite3_bind_text
#pragma weak sqlite3_bind_null
#pragma weak sqlite3_step
#pragma weak sqlite3_column_int64
#pragma weak sqlite3_column_double
#pragma weak sqlite3_column_text
#pragma weak sqlite3_column_bytes
#pragma weak sqlite3_column_count
#pragma weak sqlite3_column_name
#pragma weak sqlite3_column_type
#pragma weak sqlite3_finalize
#pragma weak sqlite3_reset
#pragma weak sqlite3_open_v2
#pragma weak sqlite3_busy_timeout
#pragma weak sqlite3_stmt_busy
#pragma weak sqlite3_db_handle
#pragma weak sqlite3_clear_bindings
#pragma weak sqlite3_progress_handler
#pragma weak sqlite3_stmt_readonly
#include <strings.h>
#include <sys/stat.h>
#if defined(__APPLE__)
#include <crt_externs.h>
#endif
#include <unistd.h>
#include <fcntl.h>
#include <dirent.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <pthread.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <poll.h>
#include <spawn.h>
#include <sys/wait.h>
#include <signal.h>
#include <dlfcn.h>
#include <errno.h>
#if defined(__linux__)
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif
#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define XENITH_ASAN 1
#include <sanitizer/common_interface_defs.h>
#include <sanitizer/asan_interface.h>
#endif
#endif
#include <stdint.h>
#include <time.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>
// glibc declares memmem only under _GNU_SOURCE. Called undeclared, it is
// implicitly an int function, and gcc 12 truncates the pointer it returns
// with only a warning, so the runtime carries its own.
static void *xenith_memmem(const void *haystack, size_t haystack_len, const void *needle, size_t needle_len) { const unsigned char *bytes = haystack; if (needle_len == 0) return (void *)haystack; if (haystack_len < needle_len) return NULL; for (size_t i = 0; i + needle_len <= haystack_len; i++) if (bytes[i] == *(const unsigned char *)needle && !memcmp(bytes + i, needle, needle_len)) return (void *)(bytes + i); return NULL; }
typedef struct { int8_t pending; unsigned char *message; int64_t message_len; const unsigned char *code; int64_t code_len; const unsigned char *name; int64_t name_len; } XenithError;
// Generated code reads `pending`, which must stay the first field.
XenithError xenith_error = {0, NULL, 0, NULL, 0, NULL, 0};
// Constant data in the generated object. codegen.rs writes both with these layouts.
typedef struct { const unsigned char *source; int64_t source_len; const unsigned char *file; int64_t file_len; const unsigned char *name; int64_t name_len; } XenithErrorFunction;
typedef struct { const XenithErrorFunction *function; int64_t offset; } XenithErrorSite;
static const XenithErrorFunction xenith_unknown_function = {NULL, 0, (const unsigned char *)"unknown", 7, (const unsigned char *)"unknown", 7};
static const XenithErrorSite xenith_unknown_site = {&xenith_unknown_function, 0};
// Where the code that is running would raise an error, and where the last one was raised.
const XenithErrorSite *xenith_error_site = &xenith_unknown_site;
static const XenithErrorSite *xenith_raised_at = &xenith_unknown_site;
// Where the references are in a value: in the elements of a list, the values of a map or
// the captures of a closure. A step is a reference at `offset`, or a guard: unless the
// enum tag at `offset` is `tag`, the next `skip` steps don't apply. codegen.rs writes
// these as constants.
enum { XENITH_STEP_TEXT = 1, XENITH_STEP_OBJECT = 2, XENITH_STEP_GUARD = 3 };
typedef struct { int64_t kind, offset, tag, skip; } XenithStep;
typedef struct { int64_t count; XenithStep steps[]; } XenithDescriptor;
static const XenithDescriptor xenith_text_elements = {1, {{XENITH_STEP_TEXT, 0, 0, 0}}};
static const XenithDescriptor xenith_object_elements = {1, {{XENITH_STEP_OBJECT, 0, 0, 0}}};
// Comes right before every reference-counted object, and before every text a program can
// have. Texts in the program's source and the runtime's placeholder objects have one
// without the magic number: they are never freed, and retaining them does nothing.
// `capacity` is how many elements a list has room for, or how many slots a closure has.
enum { XENITH_LIST = 0, XENITH_CLOSURE = 1, XENITH_TEXT = 2, XENITH_MAP = 3, XENITH_PROMISE = 4 };
typedef struct { uint32_t magic; uint16_t kind, pool; int64_t references; const XenithDescriptor *descriptor; int64_t capacity; } XenithRcHeader;
#define XENITH_RC_MAGIC UINT32_C(0x58454e52)
static int64_t xenith_live_allocations = 0;
static struct { XenithRcHeader header; unsigned char value[8]; } xenith_empty_text_object;
#define xenith_empty_text (xenith_empty_text_object.value)
void xenith_allocation_failure(void);
void xenith_retain(void *);
void xenith_release(void *);
// Small blocks come from pools, one for each size, and go back to them when they are
// freed. Taking one from a pool is a few instructions, which malloc isn't. Blocks are a
// multiple of 16 bytes, and pool n has those of n * 16. The memory in a pool is only used
// for blocks of that size from then on. A program has one thread, so there are no locks.
// Tools that find mistakes with memory need to see every block, so they get no pools.
#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define XENITH_NO_POOLS
#endif
#endif
#if defined(XENITH_NO_POOLS) || defined(__SANITIZE_ADDRESS__)
enum { XENITH_POOLS = 0 };
#else
enum { XENITH_POOLS = 32 };
#endif
enum { XENITH_CHUNK = 65536 };
typedef struct XenithFreeBlock { struct XenithFreeBlock *next; } XenithFreeBlock;
static XenithFreeBlock *xenith_pools[XENITH_POOLS + 1];
static unsigned char *xenith_chunk; static size_t xenith_chunk_left;
// The pool for a block, or 0 if it is too large for one.
static inline unsigned xenith_pool_of(size_t size) { size_t pool = (size + 15) / 16; return pool <= XENITH_POOLS ? (unsigned)pool : 0; }
static __attribute__((noinline)) void *xenith_pool_fill(unsigned pool) {
    size_t size = pool * 16;
    if (xenith_chunk_left < size) {
        unsigned char *chunk = malloc(XENITH_CHUNK);
        if (!chunk) return NULL;
        if (xenith_chunk_left) { XenithFreeBlock *rest = (XenithFreeBlock *)xenith_chunk; unsigned fits = (unsigned)(xenith_chunk_left / 16); rest->next = xenith_pools[fits]; xenith_pools[fits] = rest; }
        xenith_chunk = chunk; xenith_chunk_left = XENITH_CHUNK;
    }
    void *block = xenith_chunk;
    xenith_chunk += size; xenith_chunk_left -= size;
    return block;
}
static inline void *xenith_block_alloc(size_t size, unsigned pool) {
    if (!pool) return malloc(size ? size : 1);
    XenithFreeBlock *block = xenith_pools[pool];
    if (!block) return xenith_pool_fill(pool);
    xenith_pools[pool] = block->next;
    return block;
}
static inline void xenith_block_free(void *raw, unsigned pool) {
    if (!pool) { free(raw); return; }
    XenithFreeBlock *block = raw;
    block->next = xenith_pools[pool]; xenith_pools[pool] = block;
}
static XenithRcHeader *xenith_object_alloc(int64_t size, uint16_t kind) {
    if (size < 0 || size > INT64_MAX - (int64_t)sizeof(XenithRcHeader)) { xenith_allocation_failure(); return NULL; }
    size_t total = sizeof(XenithRcHeader) + (size_t)size; unsigned pool = xenith_pool_of(total);
    XenithRcHeader *header = xenith_block_alloc(total, pool);
    if (!header) { xenith_allocation_failure(); return NULL; }
    *header = (XenithRcHeader){XENITH_RC_MAGIC, kind, (uint16_t)pool, 1, NULL, 0};
    xenith_live_allocations++;
    return header;
}
// Makes an object larger, which moves it. Gives NULL, and leaves it alone, if there is no room.
static XenithRcHeader *xenith_object_grow(XenithRcHeader *header, int64_t size) {
    if (size > INT64_MAX - (int64_t)sizeof(XenithRcHeader)) return NULL;
    size_t total = sizeof(XenithRcHeader) + (size_t)size, old = header->pool * (size_t)16;
    if (!header->pool) return realloc(header, total);
    if (total <= old) return header;
    unsigned pool = xenith_pool_of(total);
    XenithRcHeader *grown = xenith_block_alloc(total, pool);
    if (!grown) return NULL;
    memcpy(grown, header, old); grown->pool = (uint16_t)pool;
    xenith_block_free(header, header->pool);
    return grown;
}
// Room for a text that the program will own. Text never changes once the program has it.
static unsigned char *xenith_text_alloc(int64_t size) { XenithRcHeader *header = xenith_object_alloc(size, XENITH_TEXT); return header ? (unsigned char *)(header + 1) : NULL; }
static void *xenith_text_grow(void *text, int64_t size) { XenithRcHeader *header = xenith_object_grow((XenithRcHeader *)text - 1, size); return header ? header + 1 : NULL; }
// Makes a text the program owns out of any memory.
static void xenith_text(const void *data, int64_t length, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; if (length <= 0) return; unsigned char *text = xenith_text_alloc(length); if (!text) return; memcpy(text, data, (size_t)length); *out = text; *out_len = length; }
static _Thread_local unsigned char xenith_error_message_slot[256];
static _Thread_local unsigned char xenith_error_code_slot[32];
static _Thread_local unsigned char xenith_error_name_slot[64];
const char *xenith_error_help(void);
static void xenith_error_position(int64_t *line, int64_t *column) { const XenithErrorSite *site = xenith_raised_at; *line = 1; *column = 1; for (int64_t i = 0; i < site->offset && i < site->function->source_len; i++) { if (site->function->source[i] == '\n') { *line += 1; *column = 1; } else *column += 1; } }
int64_t xenith_error_line_value(void) { int64_t line, column; xenith_error_position(&line, &column); return line; }
int64_t xenith_error_column_value(void) { int64_t line, column; xenith_error_position(&line, &column); return column; }
void xenith_error_clear(void) { if (xenith_error.message && xenith_error.message != xenith_error_message_slot) free(xenith_error.message); xenith_error = (XenithError){0, NULL, 0, NULL, 0, NULL, 0}; }
// Gives a catch the values of its `Error`, in the order of the struct's fields, and
// clears the error. The program owns the texts.
void xenith_error_catch(int64_t *lanes) {
    const char *help = xenith_error_help();
    const XenithErrorFunction *function = xenith_raised_at->function;
    const struct { const void *text; int64_t length; int lane; } texts[] = {{xenith_error.message, xenith_error.message_len, 0}, {xenith_error.code, xenith_error.code_len, 2}, {xenith_error.name, xenith_error.name_len, 4}, {help, (int64_t)strlen(help), 6}, {function->name, function->name_len, 8}, {function->file, function->file_len, 13}};
    for (int i = 0; i < 6; i++) { unsigned char *text = xenith_empty_text; xenith_text(texts[i].text, texts[i].length, &text, &lanes[texts[i].lane + 1]); lanes[texts[i].lane] = (int64_t)(intptr_t)text; }
    lanes[10] = xenith_raised_at->offset;
    xenith_error_position(&lanes[11], &lanes[12]);
    xenith_error_clear();
}
int8_t xenith_error_pending(void) { return xenith_error.pending; }
const char *xenith_error_help(void);
// With XENITH_MESSAGE_FORMAT=json, an uncaught error is reported on stderr as one
// JSON object with the fields of a compiler diagnostic (see docs/cli.md), so a
// tool that runs a Xenith program can show where it failed.
static int xenith_message_format_json(void) { const char *format = getenv("XENITH_MESSAGE_FORMAT"); return format && !strcmp(format, "json"); }
static void xenith_json_report_text(const char *text, int64_t length) { fputc('"', stderr); for (int64_t i = 0; text && i < length; i++) { unsigned char c = (unsigned char)text[i]; if (c == '"' || c == '\\') { fputc('\\', stderr); fputc(c, stderr); } else if (c == '\n') fputs("\\n", stderr); else if (c == '\r') fputs("\\r", stderr); else if (c == '\t') fputs("\\t", stderr); else if (c < 0x20) fprintf(stderr, "\\u%04x", c); else fputc(c, stderr); } fputc('"', stderr); }
static void xenith_json_report_number(long long value) { if (value > 0) fprintf(stderr, "%lld", value); else fputs("null", stderr); }
static void xenith_error_report_json(void) { const char *help = xenith_error_help(); fputs("{\"type\":\"diagnostic\",\"phase\":\"runtime\",\"severity\":\"error\",\"code\":", stderr); xenith_json_report_text(xenith_error.code ? (const char *)xenith_error.code : "XEN0000", xenith_error.code ? xenith_error.code_len : 7); fputs(",\"message\":", stderr); xenith_json_report_text(xenith_error.message ? (const char *)xenith_error.message : "an unknown error occurred", xenith_error.message ? xenith_error.message_len : 25); fputs(",\"file\":", stderr); xenith_json_report_text((const char *)xenith_raised_at->function->file, xenith_raised_at->function->file_len); fputs(",\"line\":", stderr); xenith_json_report_number((long long)xenith_error_line_value()); fputs(",\"column\":", stderr); xenith_json_report_number((long long)xenith_error_column_value()); fputs(",\"end_line\":null,\"end_column\":null,\"note\":null,\"help\":", stderr); if (help && *help) xenith_json_report_text(help, (int64_t)strlen(help)); else fputs("null", stderr); fputs(",\"function\":", stderr); xenith_json_report_text((const char *)xenith_raised_at->function->name, xenith_raised_at->function->name_len); fputs("}\n", stderr); }
static void xenith_error_report(void) { if (xenith_message_format_json()) { xenith_error_report_json(); return; } fprintf(stderr, "Xenith error %.*s (%.*s) in %.*s at %.*s:%lld:%lld (byte %lld): %.*s\nhelp: %s\n", (int)xenith_error.code_len, xenith_error.code ? (const char *)xenith_error.code : "unknown", (int)xenith_error.name_len, xenith_error.name ? (const char *)xenith_error.name : "Error", (int)xenith_raised_at->function->name_len, (const char *)xenith_raised_at->function->name, (int)xenith_raised_at->function->file_len, (const char *)xenith_raised_at->function->file, (long long)xenith_error_line_value(), (long long)xenith_error_column_value(), (long long)xenith_raised_at->offset, (int)xenith_error.message_len, xenith_error.message ? (const char *)xenith_error.message : "an unknown error occurred", xenith_error_help()); }
void xenith_error_abort_if_pending(void) { if (xenith_error.pending) { xenith_error_report(); exit(1); } }
void xenith_error_raise(const unsigned char *message, int64_t message_len, const unsigned char *code, int64_t code_len, const unsigned char *name, int64_t name_len) { if (xenith_error.pending) return; xenith_error_clear(); xenith_error.pending = 1; xenith_raised_at = xenith_error_site; if (message_len > 0 && message_len < (int64_t)sizeof(xenith_error_message_slot)) { xenith_error.message = malloc((size_t)message_len); } if (xenith_error.message) { memcpy(xenith_error.message, message, (size_t)message_len); } else { xenith_error.message = xenith_error_message_slot; message_len = message_len < (int64_t)sizeof(xenith_error_message_slot) ? message_len : (int64_t)sizeof(xenith_error_message_slot) - 1; memcpy(xenith_error.message, message, (size_t)message_len); } xenith_error.message_len = message_len; code_len = code_len < (int64_t)sizeof(xenith_error_code_slot) ? code_len : (int64_t)sizeof(xenith_error_code_slot) - 1; name_len = name_len < (int64_t)sizeof(xenith_error_name_slot) ? name_len : (int64_t)sizeof(xenith_error_name_slot) - 1; memcpy(xenith_error_code_slot, code, (size_t)code_len); memcpy(xenith_error_name_slot, name, (size_t)name_len); xenith_error.code = xenith_error_code_slot; xenith_error.code_len = code_len; xenith_error.name = xenith_error_name_slot; xenith_error.name_len = name_len; }
static void xenith_raise(const char *message, const char *code, const char *name) { xenith_error_raise((const unsigned char *)message, (int64_t)strlen(message), (const unsigned char *)code, (int64_t)strlen(code), (const unsigned char *)name, (int64_t)strlen(name)); }
void xenith_allocation_failure(void) { const unsigned char message[] = "allocation failed"; const unsigned char code[] = "XEN005"; const unsigned char name[] = "Allocation Failure"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); }
const char *xenith_error_help(void) { if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN003", 6)) return "check that the divisor is not zero"; if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN004", 6)) return "check the collection index or map key before accessing it"; if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN005", 6)) return "reduce the requested allocation or process data in smaller pieces"; if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN006", 6)) return "avoid storing a closure inside its own capture graph; pass it as an argument instead"; if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN017", 6)) return "use a wider integer type or check the value before arithmetic"; if (xenith_error.code_len == 6 && !memcmp(xenith_error.code, "XEN300", 6)) return "handle this operation with try/catch if the failure is expected"; return "inspect the operation described above and handle its failure path"; }
const unsigned char *xenith_error_hint(void) { return (const unsigned char *)xenith_error_help(); }
int64_t xenith_error_hint_len(void) { return (int64_t)strlen(xenith_error_help()); }
const unsigned char *xenith_error_function(void) { return xenith_raised_at->function->name; }
int64_t xenith_error_function_len(void) { return xenith_raised_at->function->name_len; }
int64_t xenith_error_offset_value(void) { return xenith_raised_at->offset; }
const unsigned char *xenith_error_file(void) { return xenith_raised_at->function->file; }
int64_t xenith_error_file_len(void) { return xenith_raised_at->function->file_len; }
void xenith_format_i64(int64_t value, unsigned char *buffer, int64_t *out_len) {
    static const char pairs[] = "00010203040506070809101112131415161718192021222324252627282930313233343536373839404142434445464748495051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";
    unsigned char digits[20]; int at = 20;
    uint64_t rest = value < 0 ? 0 - (uint64_t)value : (uint64_t)value;
    while (rest >= 100) { at -= 2; memcpy(digits + at, pairs + rest % 100 * 2, 2); rest /= 100; }
    if (rest >= 10) { at -= 2; memcpy(digits + at, pairs + rest * 2, 2); } else digits[--at] = (unsigned char)('0' + rest);
    int64_t length = 0;
    if (value < 0) buffer[length++] = '-';
    memcpy(buffer + length, digits + at, (size_t)(20 - at));
    *out_len = length + 20 - at;
}
// A number with at most two digits after the point, such as a price, without snprintf. Other
// numbers give 0. 15 digits are never ambiguous: if the closest double to the written number
// is this one, those are its digits. At least one digit follows the point.
static int xenith_format_short(double value, unsigned char *buffer, int64_t *out_len) {
    double size = fabs(value);
    if (!(size >= 0.01 && size < 1e12)) return 0;
    int64_t hundredths = llround(size * 100);
    if ((double)hundredths / 100 != size) return 0;
    int64_t length = 0;
    if (value < 0) buffer[length++] = '-';
    int64_t digits;
    xenith_format_i64(hundredths / 100, buffer + length, &digits);
    length += digits;
    buffer[length++] = '.'; buffer[length++] = (unsigned char)('0' + hundredths / 10 % 10);
    if (hundredths % 10) buffer[length++] = (unsigned char)('0' + hundredths % 10);
    *out_len = length;
    return 1;
}
// The shortest text that reads back as the same double, with ".0" on whole numbers so the text still reads as a float. The buffer holds 32 bytes.
// 15 digits give any number that has at most that many as it was written, without zeros at the end. Only the very smallest have fewer correct digits.
void xenith_format_f64(double value, unsigned char *buffer, int64_t *out_len) { if (xenith_format_short(value, buffer, out_len)) return; char text[32]; int length = 0; if (isnan(value)) length = snprintf(text, sizeof(text), "nan"); else if (isinf(value)) length = snprintf(text, sizeof(text), value < 0 ? "-inf" : "inf"); else { for (int precision = fabs(value) < 1e-290 ? 1 : 15; precision <= 17; precision++) { length = snprintf(text, sizeof(text), "%.*g", precision, value); if (strtod(text, NULL) == value) break; } if (strchr(text, 'e') && fabs(value) >= 1 && fabs(value) < 1e15) length = snprintf(text, sizeof(text), "%.0f", value); if (length > 0 && length < 29 && !strpbrk(text, ".e")) { memcpy(text + length, ".0", 3); length += 2; } } if (length < 0) length = 0; if (length > 31) length = 31; memcpy(buffer, text, (size_t)length); *out_len = length; }
int32_t xenith_i32_checked(int64_t value) { if (value < INT32_MIN || value > INT32_MAX) { const unsigned char message[] = "integer overflow"; const unsigned char code[] = "XEN017"; const unsigned char name[] = "Integer Overflow"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); return 0; } return (int32_t)value; }
void xenith_raise_overflow(void) { xenith_raise("integer overflow", "XEN017", "Integer Overflow"); }
void xenith_raise_division_by_zero(void) { xenith_raise("cannot divide by zero", "XEN003", "Division by Zero"); }
// The whole numbers of 128 bits come as a low and a high half.
typedef unsigned __int128 xenith_u128;
typedef __int128 xenith_i128;
static xenith_u128 xenith_wide(uint64_t low, int64_t high) { return ((xenith_u128)(uint64_t)high << 64) | low; }
static void xenith_wide_out(xenith_u128 value, uint64_t *out) { out[0] = (uint64_t)value; out[1] = (uint64_t)(value >> 64); }
// Multiplying without __builtin_mul_overflow, which some C libraries have no 128 bits of.
static int xenith_wide_multiply(xenith_u128 a, xenith_u128 b, xenith_u128 *result) { *result = a * b; return a && b > ~(xenith_u128)0 / a; }
void xenith_wide_arithmetic(uint64_t low, int64_t high, uint64_t other_low, int64_t other_high, int64_t operator, int64_t is_unsigned, uint64_t *out) {
    out[0] = out[1] = 0;
    xenith_u128 a = xenith_wide(low, high), b = xenith_wide(other_low, other_high), result = 0; int overflow = 0;
    if (operator == '/' && !b) { xenith_raise_division_by_zero(); return; }
    if (is_unsigned) {
        if (operator == '+') overflow = __builtin_add_overflow(a, b, &result);
        else if (operator == '-') overflow = __builtin_sub_overflow(a, b, &result);
        else if (operator == '*') overflow = xenith_wide_multiply(a, b, &result);
        else result = a / b;
    } else {
        xenith_i128 x = (xenith_i128)a, y = (xenith_i128)b, signed_result = 0;
        if (operator == '+') overflow = __builtin_add_overflow(x, y, &signed_result);
        else if (operator == '-') overflow = __builtin_sub_overflow(x, y, &signed_result);
        else {
            // On the sizes of the two, and then the sign: the smallest has no positive counterpart.
            int negative = (x < 0) != (y < 0); xenith_u128 size = 0, most = (xenith_u128)1 << 127;
            xenith_u128 first = x < 0 ? 0 - a : a, second = y < 0 ? 0 - b : b;
            if (operator == '*') overflow = xenith_wide_multiply(first, second, &size); else size = first / second;
            if (size > most || (size == most && !negative)) overflow = 1;
            signed_result = (xenith_i128)(negative ? 0 - size : size);
        }
        result = (xenith_u128)signed_result;
    }
    if (overflow) { xenith_raise_overflow(); return; }
    xenith_wide_out(result, out);
}
double xenith_wide_to_f64(uint64_t low, int64_t high, int64_t is_unsigned) { xenith_u128 value = xenith_wide(low, high); return is_unsigned ? (double)value : (double)(xenith_i128)value; }
float xenith_wide_to_f32(uint64_t low, int64_t high, int64_t is_unsigned) { xenith_u128 value = xenith_wide(low, high); return is_unsigned ? (float)value : (float)(xenith_i128)value; }
void xenith_f64_to_wide(double value, int64_t is_unsigned, uint64_t *out) {
    out[0] = out[1] = 0;
    if (is_unsigned ? !(value > -1.0 && value < 0x1p128) : !(value >= -0x1p127 && value < 0x1p127)) { xenith_raise_overflow(); return; }
    xenith_wide_out(is_unsigned ? (xenith_u128)value : (xenith_u128)(xenith_i128)value, out);
}
void xenith_format_wide(uint64_t low, int64_t high, int64_t is_unsigned, unsigned char *buffer, int64_t *out_len) {
    xenith_u128 value = xenith_wide(low, high); int negative = !is_unsigned && high < 0; if (negative) value = 0 - value;
    unsigned char digits[40]; int at = 40;
    do { digits[--at] = (unsigned char)('0' + (int)(value % 10)); value /= 10; } while (value);
    int64_t length = 0; if (negative) buffer[length++] = '-';
    memcpy(buffer + length, digits + at, (size_t)(40 - at)); *out_len = length + 40 - at;
}
void xenith_format_u64(uint64_t value, unsigned char *buffer, int64_t *out_len) { xenith_format_wide(value, 0, 1, buffer, out_len); }
// As xenith_format_f64, with the digits that tell one float of 32 bits from the next.
void xenith_format_f32(float value, unsigned char *buffer, int64_t *out_len) {
    char text[48]; int length = 0;
    if (isnan(value)) length = snprintf(text, sizeof(text), "nan");
    else if (isinf(value)) length = snprintf(text, sizeof(text), value < 0 ? "-inf" : "inf");
    else {
        for (int precision = 6; precision <= 9; precision++) { length = snprintf(text, sizeof(text), "%.*g", precision, (double)value); if (strtof(text, NULL) == value) break; }
        if (strchr(text, 'e') && fabsf(value) >= 1 && fabsf(value) < 1e15f) length = snprintf(text, sizeof(text), "%.0f", (double)value);
        if (length > 0 && length < 29 && !strpbrk(text, ".e")) { memcpy(text + length, ".0", 3); length += 2; }
    }
    if (length < 0) length = 0; if (length > 31) length = 31;
    memcpy(buffer, text, (size_t)length); *out_len = length;
}
static int xenith_is_character(int64_t value) { return value >= 0 && value <= 0x10FFFF && !(value >= 0xD800 && value <= 0xDFFF); }
int32_t xenith_char_checked(int64_t value) { if (!xenith_is_character(value)) { xenith_raise("the number is not a Unicode character", "XEN019", "Invalid Character"); return 0; } return (int32_t)value; }
static int64_t xenith_utf8_put(uint32_t c, unsigned char *out) {
    if (c < 0x80) { out[0] = (unsigned char)c; return 1; }
    if (c < 0x800) { out[0] = (unsigned char)(0xC0 | c >> 6); out[1] = (unsigned char)(0x80 | (c & 0x3F)); return 2; }
    if (c < 0x10000) { out[0] = (unsigned char)(0xE0 | c >> 12); out[1] = (unsigned char)(0x80 | (c >> 6 & 0x3F)); out[2] = (unsigned char)(0x80 | (c & 0x3F)); return 3; }
    out[0] = (unsigned char)(0xF0 | c >> 18); out[1] = (unsigned char)(0x80 | (c >> 12 & 0x3F)); out[2] = (unsigned char)(0x80 | (c >> 6 & 0x3F)); out[3] = (unsigned char)(0x80 | (c & 0x3F)); return 4;
}
void xenith_format_char(int32_t value, unsigned char *buffer, int64_t *out_len) { *out_len = xenith_utf8_put((uint32_t)value, buffer); }
// Waiting, in tasks.c. While there are other tasks, they run in the meantime.
typedef struct XenithTask XenithTask;
static int64_t xenith_task_count;
static int xenith_wait_socket(int fd, int writes, int64_t milliseconds);
static void xenith_socket_forget(int fd);
static void xenith_sleep(int64_t milliseconds);
static void xenith_blocking(void (*run)(void *), void *argument);
int64_t xenith_time_unix_seconds(void) { time_t value = time(NULL); if (value == (time_t)-1) { xenith_raise("unable to read system clock", "XEN300", "Time Error"); return 0; } return (int64_t)value; }
int64_t xenith_time_unix_millis(void) { struct timespec value; if (clock_gettime(CLOCK_REALTIME, &value) != 0) { xenith_raise("unable to read system clock", "XEN300", "Time Error"); return 0; } return (int64_t)value.tv_sec * 1000 + value.tv_nsec / 1000000; }
int64_t xenith_time_monotonic_millis(void) { struct timespec value; if (clock_gettime(CLOCK_MONOTONIC, &value) != 0) { xenith_raise("unable to read monotonic clock", "XEN300", "Time Error"); return 0; } return (int64_t)value.tv_sec * 1000 + value.tv_nsec / 1000000; }
void xenith_time_sleep_millis(int64_t milliseconds) { if (milliseconds < 0) { xenith_raise("sleep duration cannot be negative", "XEN300", "Time Error"); return; } if (xenith_task_count) { xenith_sleep(milliseconds); return; } struct timespec requested = { milliseconds / 1000, (milliseconds % 1000) * 1000000 }; while (nanosleep(&requested, &requested) != 0) { if (errno != EINTR) { xenith_raise("unable to sleep", "XEN300", "Time Error"); return; } } }
static int xenith_random_fill(unsigned char *buffer, size_t length) { int fd = open("/dev/urandom", O_RDONLY); if (fd < 0) return 0; size_t offset = 0; while (offset < length) { ssize_t count = read(fd, buffer + offset, length - offset); if (count < 0 && errno == EINTR) continue; if (count <= 0) { close(fd); return 0; } offset += (size_t)count; } close(fd); return 1; }
void *xenith_list_new(int64_t, int64_t);
void *xenith_bytes_new(const unsigned char *, int64_t);
int64_t xenith_random_integer(int64_t minimum, int64_t maximum) { if (minimum > maximum) { xenith_raise("random integer minimum exceeds maximum", "XEN300", "Random Error"); return 0; } uint64_t bound = (uint64_t)maximum - (uint64_t)minimum + 1; uint64_t sample; if (bound == 0) { if (!xenith_random_fill((unsigned char *)&sample, sizeof(sample))) { xenith_raise("operating system random source is unavailable", "XEN300", "Random Error"); return 0; } return (int64_t)sample; } uint64_t threshold = (uint64_t)(-bound) % bound; do { if (!xenith_random_fill((unsigned char *)&sample, sizeof(sample))) { xenith_raise("operating system random source is unavailable", "XEN300", "Random Error"); return 0; } } while (sample < threshold); return (int64_t)((uint64_t)minimum + sample % bound); }
void *xenith_random_bytes(int64_t length) { if (length < 0 || length > 67108864) { xenith_raise("random byte length must be between 0 and 67108864", "XEN300", "Random Error"); return xenith_list_new(0, 1); } unsigned char *buffer = length ? malloc((size_t)length) : xenith_empty_text; if (length && !buffer) { xenith_allocation_failure(); return xenith_list_new(0, 1); } if (length && !xenith_random_fill(buffer, (size_t)length)) { free(buffer); xenith_raise("operating system random source is unavailable", "XEN300", "Random Error"); return xenith_list_new(0, 1); } void *result = xenith_bytes_new(buffer, length); if (length) free(buffer); return result; }
const unsigned char *xenith_error_message(void) { return xenith_error.message; }
int64_t xenith_error_message_len(void) { return xenith_error.message_len; }
const unsigned char *xenith_error_code(void) { return xenith_error.code; }
int64_t xenith_error_code_len(void) { return xenith_error.code_len; }
const unsigned char *xenith_error_name(void) { return xenith_error.name; }
int64_t xenith_error_name_len(void) { return xenith_error.name_len; }
static void xenith_print(FILE *, const unsigned char *, int64_t);
void xenith_echo(const unsigned char *data, int64_t length) {
    xenith_print(stdout, data, length);
    fputc('\n', stdout);
}
typedef struct XenithList XenithList;
typedef struct XenithMap XenithMap;
void *xenith_bytes_new(const unsigned char *, int64_t);
// The hosts of libraries make and read lists, and so does codegen.rs: `data` stays where it is.
struct XenithList { int64_t length, width, reserved[2]; unsigned char data[]; };
typedef struct { const unsigned char *key; int64_t key_len; unsigned char *value; uint64_t hash; } XenithMapEntry;
// `entries` holds the keys in the order they were added. `index` is a hash table of
// positions in it, each plus one, with 0 for a free slot. It is made by the first lookup
// in a map of more than XENITH_MAP_SCAN keys, and only then do entries have a `hash`.
// Of entries with the same key, which a literal or JSON can have, the first counts and
// is the one in the index, so `indexed` can be less than `length`.
struct XenithMap { int64_t length, width; XenithMapEntry *entries; int64_t capacity; uint32_t *index; int64_t index_size, indexed; };
static XenithRcHeader *xenith_rc_find(void *raw) { if (!raw) return NULL; XenithRcHeader *header = (XenithRcHeader *)raw - 1; return header->magic == XENITH_RC_MAGIC ? header : NULL; }
static struct { XenithRcHeader header; unsigned char value[256]; } xenith_error_slot_object;
#define xenith_error_slot (xenith_error_slot_object.value)
// The next reference in a value, starting at `*step`, or NULL after the last one.
static void *xenith_next_reference(const XenithDescriptor *descriptor, int64_t *step, const void *value) {
    while (descriptor && *step < descriptor->count) {
        const XenithStep *current = &descriptor->steps[(*step)++];
        const unsigned char *place = (const unsigned char *)value + current->offset;
        if (current->kind == XENITH_STEP_GUARD) { int32_t tag; memcpy(&tag, place, 4); if (tag != current->tag) *step += current->skip; continue; }
        void *reference; memcpy(&reference, place, 8);
        if (reference) return reference;
    }
    return NULL;
}
static void xenith_retain_value(const XenithDescriptor *descriptor, const void *value) { void *reference; for (int64_t step = 0; (reference = xenith_next_reference(descriptor, &step, value)); ) xenith_retain(reference); }
static void xenith_release_value(const XenithDescriptor *descriptor, const void *value) { void *reference; for (int64_t step = 0; (reference = xenith_next_reference(descriptor, &step, value)); ) xenith_release(reference); }
static int xenith_closure_reaches(void *current, void *target, int depth) { if (current == target) return 1; if (!current || depth >= 64) return 0; XenithRcHeader *header = xenith_rc_find(current); if (!header || header->kind != XENITH_CLOSURE) return 0; void *reference; for (int64_t step = 0; (reference = xenith_next_reference(header->descriptor, &step, current)); ) if (xenith_closure_reaches(reference, target, depth + 1)) return 1; return 0; }
void *xenith_rc_alloc(int64_t size) { XenithRcHeader *header = xenith_object_alloc(size, XENITH_LIST); return header ? memset(header + 1, 0, (size_t)size) : NULL; }
void xenith_retain(void *raw) { XenithRcHeader *header = xenith_rc_find(raw); if (header && header->references > 0) header->references++; }
static void *xenith_map_value_alloc(XenithMap *map) { return xenith_block_alloc((size_t)map->width, xenith_pool_of((size_t)map->width)); }
static void xenith_map_value_free(XenithMap *map, void *value) { if (value) xenith_block_free(value, xenith_pool_of((size_t)map->width)); }
// Not inlined, and asked for last: this must not cost other objects anything.
static __attribute__((noinline)) void xenith_promise_free(void *raw, const XenithDescriptor *descriptor);
static void xenith_destroy(XenithRcHeader *header) {
    void *raw = header + 1;
    if (header->kind == XENITH_CLOSURE) xenith_release_value(header->descriptor, raw);
    if (header->kind == XENITH_LIST && header->descriptor) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) xenith_release_value(header->descriptor, list->data + i * list->width); }
    if (header->kind == XENITH_PROMISE) xenith_promise_free(raw, header->descriptor);
    else if (header->kind == XENITH_MAP) {
        XenithMap *map = raw;
        for (int64_t i = 0; i < map->length; i++) { XenithMapEntry *entry = &map->entries[i]; if (entry->value) xenith_release_value(header->descriptor, entry->value); xenith_release((void *)entry->key); xenith_map_value_free(map, entry->value); }
        free(map->entries); free(map->index);
    }
    header->magic = 0; xenith_live_allocations--; xenith_block_free(header, header->pool);
}
// Lists, maps and closures own the references in them, and text is shared like any other
// object: what is kept is retained, and what isn't needed any more is released.
void xenith_release(void *raw) { XenithRcHeader *header = xenith_rc_find(raw); if (header && header->references > 0 && --header->references == 0) xenith_destroy(header); }
// For generated code, which counts in place: the count of this object just became zero.
void xenith_free(void *raw) { xenith_destroy((XenithRcHeader *)raw - 1); }
// Tells a list or map where the references in its elements are, if it doesn't know.
void xenith_set_descriptor(void *raw, const XenithDescriptor *descriptor) { XenithRcHeader *header = xenith_rc_find(raw); if (header && !header->descriptor) header->descriptor = descriptor; }
// For the values of a library's host, whose texts can be anywhere. They become texts of
// the program, except where `before` has the same one.
void xenith_adopt_texts(void *value, const void *before, const XenithDescriptor *descriptor) { for (int64_t i = 0; i < descriptor->count; i++) { const XenithStep *step = &descriptor->steps[i]; unsigned char *place = (unsigned char *)value + step->offset; if (step->kind == XENITH_STEP_GUARD) { int32_t tag; memcpy(&tag, place, 4); if (tag != step->tag) i += step->skip; continue; } if (step->kind != XENITH_STEP_TEXT || (before && !memcmp(place, (const unsigned char *)before + step->offset, 8))) continue; unsigned char *text; int64_t length; memcpy(&text, place, 8); memcpy(&length, place + 8, 8); xenith_text(text, length, &text, &length); memcpy(place, &text, 8); memcpy(place + 8, &length, 8); } }
// The other way round: where `value` still has the text that was `passed` to a function,
// the host gets its `original` back.
void xenith_return_texts(void *value, const void *passed, const void *original, const XenithDescriptor *descriptor) { for (int64_t i = 0; i < descriptor->count; i++) { const XenithStep *step = &descriptor->steps[i]; unsigned char *place = (unsigned char *)value + step->offset; if (step->kind == XENITH_STEP_GUARD) { int32_t tag; memcpy(&tag, place, 4); if (tag != step->tag) i += step->skip; continue; } if (step->kind != XENITH_STEP_TEXT || memcmp(place, (const unsigned char *)passed + step->offset, 8)) continue; void *text; memcpy(&text, place, 8); xenith_release(text); memcpy(place, (const unsigned char *)original + step->offset, 16); } }
int64_t xenith_rc_live(void) { return xenith_live_allocations; }
static void xenith_fs_error(const char *message, unsigned char **out, int64_t *length) { xenith_text(message, (int64_t)strlen(message), out, length); }
void xenith_fs_read(const unsigned char *path, int64_t path_len, unsigned char **data, int64_t *data_len, unsigned char **error, int64_t *error_len) { *data = xenith_empty_text; *data_len = 0; *error = xenith_empty_text; *error_len = 0; char *name = malloc((size_t)path_len + 1); if (!name) { xenith_allocation_failure(); return; } memcpy(name, path, (size_t)path_len); name[path_len] = 0; FILE *file = fopen(name, "rb"); free(name); if (!file) { xenith_fs_error("unable to open file", error, error_len); return; } if (fseek(file, 0, SEEK_END) != 0) { fclose(file); xenith_fs_error("unable to seek file", error, error_len); return; } long size = ftell(file); if (size < 0 || fseek(file, 0, SEEK_SET) != 0) { fclose(file); xenith_fs_error("unable to determine file size", error, error_len); return; } *data_len = (int64_t)size; *data = size ? xenith_text_alloc((int64_t)size) : xenith_empty_text; if (!*data && size) { fclose(file); xenith_allocation_failure(); *data = xenith_empty_text; *data_len = 0; return; } if (size && fread(*data, 1, (size_t)size, file) != (size_t)size) { xenith_release(*data); *data = xenith_empty_text; *data_len = 0; fclose(file); xenith_fs_error("unable to read file", error, error_len); return; } fclose(file); }
void xenith_fs_write(const unsigned char *path, int64_t path_len, const unsigned char *data, int64_t data_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; char *name = malloc((size_t)path_len + 1); if (!name) { xenith_allocation_failure(); return; } memcpy(name, path, (size_t)path_len); name[path_len] = 0; FILE *file = fopen(name, "wb"); free(name); if (!file) { xenith_fs_error("unable to open file for writing", error, error_len); return; } if (data_len && fwrite(data, 1, (size_t)data_len, file) != (size_t)data_len) { fclose(file); xenith_fs_error("unable to write file", error, error_len); return; } if (fclose(file) != 0) xenith_fs_error("unable to close file", error, error_len); }
void xenith_fs_append(const unsigned char *path, int64_t path_len, const unsigned char *data, int64_t data_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; char *name = malloc((size_t)path_len + 1); if (!name) { xenith_allocation_failure(); return; } memcpy(name, path, (size_t)path_len); name[path_len] = 0; FILE *file = fopen(name, "ab"); free(name); if (!file) { xenith_fs_error("unable to open file for appending", error, error_len); return; } if (data_len && fwrite(data, 1, (size_t)data_len, file) != (size_t)data_len) { fclose(file); xenith_fs_error("unable to append file", error, error_len); return; } if (fclose(file) != 0) xenith_fs_error("unable to close file", error, error_len); }
static char *xenith_fs_path(const unsigned char *path, int64_t path_len) { if (path_len < 0 || path_len == INT64_MAX) { xenith_allocation_failure(); return NULL; } char *name = malloc((size_t)path_len + 1); if (!name) { xenith_allocation_failure(); return NULL; } memcpy(name, path, (size_t)path_len); name[path_len] = 0; return name; }
void xenith_fs_remove(const unsigned char *path, int64_t path_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; char *name = xenith_fs_path(path, path_len); if (!name) return; if (remove(name) != 0) xenith_fs_error("unable to remove path", error, error_len); free(name); }
void xenith_fs_create_dir(const unsigned char *path, int64_t path_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; char *name = xenith_fs_path(path, path_len); if (!name) return; for (char *cursor = name + 1; *cursor; cursor++) if (*cursor == '/') { *cursor = 0; if (mkdir(name, 0777) != 0 && errno != EEXIST) { xenith_fs_error("unable to create directory", error, error_len); free(name); return; } *cursor = '/'; } if (mkdir(name, 0777) != 0 && errno != EEXIST) xenith_fs_error("unable to create directory", error, error_len); free(name); }
void xenith_fs_remove_dir(const unsigned char *path, int64_t path_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; char *name = xenith_fs_path(path, path_len); if (!name) return; if (rmdir(name) != 0) xenith_fs_error("unable to remove directory", error, error_len); free(name); }
int8_t xenith_fs_exists(const unsigned char *path, int64_t path_len) { char *name = xenith_fs_path(path, path_len); if (!name) return 0; struct stat info; int8_t result = stat(name, &info) == 0; free(name); return result; }
int8_t xenith_fs_is_file(const unsigned char *path, int64_t path_len) { char *name = xenith_fs_path(path, path_len); if (!name) return 0; struct stat info; int8_t result = stat(name, &info) == 0 && S_ISREG(info.st_mode); free(name); return result; }
int8_t xenith_fs_is_dir(const unsigned char *path, int64_t path_len) { char *name = xenith_fs_path(path, path_len); if (!name) return 0; struct stat info; int8_t result = stat(name, &info) == 0 && S_ISDIR(info.st_mode); free(name); return result; }
void xenith_fs_size(const unsigned char *path, int64_t path_len, int64_t *size, unsigned char **error, int64_t *error_len) { *size = 0; *error = xenith_empty_text; *error_len = 0; char *name = xenith_fs_path(path, path_len); if (!name) return; struct stat info; if (stat(name, &info) != 0) xenith_fs_error("unable to stat path", error, error_len); else *size = (int64_t)info.st_size; free(name); }
void *xenith_closure_new(int64_t slots) { if (slots < 0 || slots > (INT64_MAX / (int64_t)sizeof(int64_t)) - 1) { xenith_allocation_failure(); return xenith_error_slot; } void *raw = xenith_rc_alloc(((slots + 1) * (int64_t)sizeof(int64_t))); if (!raw) return xenith_error_slot; XenithRcHeader *header = ((XenithRcHeader *)raw) - 1; header->kind = XENITH_CLOSURE; header->capacity = slots; return raw; }
void xenith_closure_set_descriptor(void *raw, const XenithDescriptor *descriptor) { XenithRcHeader *header = xenith_rc_find(raw); if (!header || header->kind != XENITH_CLOSURE) return; void *reference; for (int64_t step = 0; (reference = xenith_next_reference(descriptor, &step, raw)); ) if (xenith_closure_reaches(reference, raw, 0)) { xenith_release_value(descriptor, raw); xenith_raise("closure reference cycle detected", "XEN006", "Reference Cycle"); return; } header->descriptor = descriptor; }
void xenith_closure_set(void *raw, int64_t slot, int64_t value) { XenithRcHeader *header = xenith_rc_find(raw); if (!xenith_error_pending() && header && header->kind == XENITH_CLOSURE && slot >= 0 && slot < header->capacity) ((int64_t *)raw)[slot] = value; }
int64_t xenith_closure_get(void *raw, int64_t slot) { return xenith_error_pending() ? 0 : ((int64_t *)raw)[slot]; }
// Puts `count` pieces of text together, each a pointer and a length.
void xenith_string_join(const int64_t *parts, int64_t count, unsigned char **out, int64_t *out_len) {
    *out = xenith_empty_text; *out_len = 0;
    int64_t length = 0;
    for (int64_t i = 0; i < count; i++) if (parts[i * 2 + 1] < 0 || __builtin_add_overflow(length, parts[i * 2 + 1], &length)) { xenith_allocation_failure(); return; }
    if (!length) return;
    unsigned char *text = xenith_text_alloc(length);
    if (!text) return;
    *out = text; *out_len = length;
    for (int64_t i = 0; i < count; i++) { memcpy(text, (const void *)(intptr_t)parts[i * 2], (size_t)parts[i * 2 + 1]); text += parts[i * 2 + 1]; }
}
// Adds the other texts to the end of the first, in its place in `parts`. Only the variable
// that is being assigned has a text with one reference, so that one can change. If it has to
// move, it gets twice the room, which makes a loop that adds to a text copy each byte about
// twice. After an error the text is as it was.
void xenith_string_append(int64_t *parts, int64_t count) {
    if (xenith_error_pending()) return;
    unsigned char *text = (unsigned char *)(intptr_t)parts[0];
    int64_t start = parts[1], length = start;
    for (int64_t i = 1; i < count; i++) if (parts[i * 2 + 1] < 0 || __builtin_add_overflow(length, parts[i * 2 + 1], &length)) { xenith_allocation_failure(); return; }
    if (length == start) return;
    XenithRcHeader *header = xenith_rc_find(text);
    int is_shared = !header || header->references != 1;
    unsigned char *grown = text;
    if (is_shared) {
        grown = xenith_text_alloc(length);
        if (!grown) return;
        memcpy(grown, text, (size_t)start);
    } else {
        int64_t room = header->pool ? header->pool * (int64_t)16 - (int64_t)sizeof(XenithRcHeader) : header->capacity;
        if (length > room) {
            room = length > INT64_MAX / 4 ? length : length * 2;
            grown = xenith_text_grow(text, room);
            if (!grown) { xenith_allocation_failure(); return; }
            (((XenithRcHeader *)grown) - 1)->capacity = room;
        }
    }
    unsigned char *end = grown + start;
    // `text = text + text` reads from the text itself, which may have moved.
    for (int64_t i = 1; i < count; i++) { const unsigned char *part = (const unsigned char *)(intptr_t)parts[i * 2]; memcpy(end, part == text ? grown : part, (size_t)parts[i * 2 + 1]); end += parts[i * 2 + 1]; }
    if (is_shared) xenith_release(text);
    parts[0] = (int64_t)(intptr_t)grown; parts[1] = length;
}
int8_t xenith_string_equal(const unsigned char *a, int64_t a_len, const unsigned char *b, int64_t b_len) { return a_len == b_len && memcmp(a, b, (size_t)a_len) == 0; }
// What a failed operation gives back. The error is noticed before these are used.
static struct { XenithRcHeader header; XenithList value; } xenith_error_list_object;
#define xenith_error_list (xenith_error_list_object.value)
static struct { XenithRcHeader header; XenithMap value; } xenith_error_map_object;
#define xenith_error_map (xenith_error_map_object.value)
void *xenith_list_new(int64_t length, int64_t width) { if (length < 0 || width < 0 || (width && length > (INT64_MAX - (int64_t)sizeof(XenithList)) / width)) { xenith_allocation_failure(); return &xenith_error_list; } XenithList *list = xenith_rc_alloc(sizeof(XenithList) + (width ? length * width : 0)); if (!list) return &xenith_error_list; list->length = length; list->width = width; return list; }
// range(start, end): the integers from start up to, not including, end.
void *xenith_list_range_i32(int32_t start, int32_t end) { int64_t count = end > start ? (int64_t)end - (int64_t)start : 0; XenithList *list = xenith_list_new(count, 4); if (xenith_error_pending()) return list; for (int64_t i = 0; i < count; i++) { int32_t value = (int32_t)((int64_t)start + i); memcpy(list->data + i * 4, &value, 4); } return list; }
void *xenith_list_range_i64(int64_t start, int64_t end) { int64_t count = 0; if (end > start && __builtin_sub_overflow(end, start, &count)) { xenith_allocation_failure(); return &xenith_error_list; } XenithList *list = xenith_list_new(count, 8); if (xenith_error_pending()) return list; for (int64_t i = 0; i < count; i++) { int64_t value = start + i; memcpy(list->data + i * 8, &value, 8); } return list; }
// Writes a new text into an element of a list or map.
static void xenith_put_text(unsigned char *place, const void *data, int64_t length) { unsigned char *text; xenith_text(data, length, &text, &length); memcpy(place, &text, 8); memcpy(place + 8, &length, 8); }
static int xenith_name_compare(const void *left, const void *right) { return strcmp(*(const char *const *)left, *(const char *const *)right); }
void xenith_fs_list(const unsigned char *path, int64_t path_len, void **out, unsigned char **error, int64_t *error_len) { *out = &xenith_error_list; *error = xenith_empty_text; *error_len = 0; char *name = xenith_fs_path(path, path_len); if (!name) return; DIR *directory = opendir(name); free(name); if (!directory) { xenith_fs_error("unable to list directory", error, error_len); return; } char **names = NULL; int64_t count = 0; struct dirent *entry; while ((entry = readdir(directory))) { if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, "..")) continue; char *copy = malloc(strlen(entry->d_name) + 1); if (!copy) { xenith_allocation_failure(); closedir(directory); return; } strcpy(copy, entry->d_name); char **grown = realloc(names, (size_t)(count + 1) * sizeof(char *)); if (!grown) { free(copy); xenith_allocation_failure(); closedir(directory); return; } names = grown; names[count++] = copy; } closedir(directory); qsort(names, (size_t)count, sizeof(char *), xenith_name_compare); XenithList *list = xenith_list_new(count, 16); if (xenith_error_pending()) { for (int64_t i = 0; i < count; i++) free(names[i]); free(names); return; } xenith_set_descriptor(list, &xenith_text_elements); for (int64_t i = 0; i < count; i++) { xenith_put_text(list->data + i * 16, names[i], (int64_t)strlen(names[i])); free(names[i]); } free(names); *out = list; }
void xenith_raise_index(void) { xenith_raise("index out of bounds", "XEN004", "Index Out of Bounds"); }
void *xenith_list_at(void *raw, int64_t index) { XenithList *list = raw; if (xenith_error_pending()) return xenith_error_slot; if (index < 0 || index >= list->length) { const unsigned char message[] = "index out of bounds"; const unsigned char code[] = "XEN004"; const unsigned char name[] = "Index Out of Bounds"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); memset(xenith_error_slot, 0, sizeof(xenith_error_slot)); return xenith_error_slot; } return list->data + index * list->width; }
void *xenith_map_new(int64_t length, int64_t width) { if (length < 0 || width < 0 || length > INT64_MAX / (int64_t)sizeof(XenithMapEntry)) { xenith_allocation_failure(); return &xenith_error_map; } XenithMap *map = xenith_rc_alloc(sizeof(XenithMap)); if (!map) return &xenith_error_map; XenithRcHeader *header = ((XenithRcHeader *)map) - 1; header->kind = XENITH_MAP; map->width = width; if (length) { map->entries = calloc((size_t)length, sizeof(XenithMapEntry)); if (!map->entries) { xenith_release(map); xenith_allocation_failure(); return &xenith_error_map; } } map->length = length; map->capacity = length; return map; }
#define XENITH_MAP_SCAN 8
static uint64_t xenith_hash_seed[2];
static pthread_once_t xenith_hash_once = PTHREAD_ONCE_INIT;
// Keys can come from outside the program, so their hashes differ in each run: nobody can
// choose keys that all land in the same place. No order depends on them.
static void xenith_hash_start(void) { if (!xenith_random_fill((unsigned char *)xenith_hash_seed, sizeof(xenith_hash_seed))) { xenith_hash_seed[0] = (uint64_t)time(NULL) ^ (uint64_t)(uintptr_t)&xenith_hash_seed; xenith_hash_seed[1] = (uint64_t)getpid() * UINT64_C(0x9e3779b97f4a7c15); } xenith_hash_seed[1] |= 1; }
static uint64_t xenith_hash_mix(uint64_t a, uint64_t b) { unsigned __int128 product = (unsigned __int128)a * b; return (uint64_t)product ^ (uint64_t)(product >> 64); }
static uint64_t xenith_hash(const unsigned char *key, int64_t length) {
    uint64_t hash = xenith_hash_seed[0] ^ (uint64_t)length;
    for (; length >= 8; key += 8, length -= 8) { uint64_t word; memcpy(&word, key, 8); hash = xenith_hash_mix(hash ^ word, xenith_hash_seed[1] ^ UINT64_C(0xa0761d6478bd642f)); }
    uint64_t rest = 0;
    for (int64_t i = 0; i < length; i++) rest |= (uint64_t)key[i] << (8 * i);
    hash = xenith_hash_mix(hash ^ rest, xenith_hash_seed[1] ^ UINT64_C(0xe7037ed1a0b428db));
    return xenith_hash_mix(hash, UINT64_C(0x9e3779b97f4a7c15));
}
static int xenith_map_is_key(const XenithMapEntry *entry, const unsigned char *key, int64_t key_len) { return entry->key_len == key_len && (!key_len || !memcmp(entry->key, key, (size_t)key_len)); }
// The slot of a key in the index, or the free slot where it belongs.
static int64_t xenith_map_slot(const XenithMap *map, const unsigned char *key, int64_t key_len, uint64_t hash) {
    int64_t mask = map->index_size - 1, slot = (int64_t)(hash & (uint64_t)mask);
    for (; map->index[slot]; slot = (slot + 1) & mask) { const XenithMapEntry *entry = &map->entries[map->index[slot] - 1]; if (entry->hash == hash && xenith_map_is_key(entry, key, key_len)) break; }
    return slot;
}
static void xenith_map_drop_index(XenithMap *map) { free(map->index); map->index = NULL; map->index_size = 0; map->indexed = 0; }
// Makes an index with room to grow. Without the memory for one, lookups go through the
// entries instead.
static void xenith_map_make_index(XenithMap *map) {
    int hashed = map->index != NULL;
    xenith_map_drop_index(map);
    if (map->length >= UINT32_MAX) return;
    int64_t size = 32;
    while (size < map->length * 2) size *= 2;
    map->index = calloc((size_t)size, sizeof(uint32_t));
    if (!map->index) return;
    map->index_size = size;
    if (!hashed) pthread_once(&xenith_hash_once, xenith_hash_start);
    for (int64_t i = 0; i < map->length; i++) {
        XenithMapEntry *entry = &map->entries[i];
        if (!hashed) entry->hash = xenith_hash(entry->key, entry->key_len);
        int64_t slot = xenith_map_slot(map, entry->key, entry->key_len, entry->hash);
        if (!map->index[slot]) { map->index[slot] = (uint32_t)(i + 1); map->indexed++; }
    }
}
// The position of a key in the entries, or -1.
static int64_t xenith_map_find(XenithMap *map, const unsigned char *key, int64_t key_len) {
    if (!map->index && map->length > XENITH_MAP_SCAN) xenith_map_make_index(map);
    if (map->index) return (int64_t)map->index[xenith_map_slot(map, key, key_len, xenith_hash(key, key_len))] - 1;
    for (int64_t i = 0; i < map->length; i++) if (xenith_map_is_key(&map->entries[i], key, key_len)) return i;
    return -1;
}
static const XenithDescriptor *xenith_map_descriptor(XenithMap *map) { XenithRcHeader *header = xenith_rc_find(map); return header ? header->descriptor : NULL; }
// The map has its own copy of each key. It ends with a zero, for C functions.
static unsigned char *xenith_map_key(const unsigned char *key, int64_t key_len) { unsigned char *copy = xenith_text_alloc(key_len + 1); if (!copy) return NULL; if (key_len) memcpy(copy, key, (size_t)key_len); copy[key_len] = 0; return copy; }
// Adds an entry for a key that the map doesn't have. The value is left for the caller.
static XenithMapEntry *xenith_map_add(XenithMap *map, const unsigned char *key, int64_t key_len) {
    if (map->length == map->capacity) {
        int64_t capacity = map->capacity ? map->capacity * 2 : 4;
        XenithMapEntry *entries = capacity > INT64_MAX / (int64_t)sizeof(XenithMapEntry) ? NULL : realloc(map->entries, (size_t)capacity * sizeof(XenithMapEntry));
        if (!entries) { xenith_allocation_failure(); return NULL; }
        map->entries = entries; map->capacity = capacity;
    }
    unsigned char *copy = xenith_map_key(key, key_len), *value = xenith_map_value_alloc(map);
    if (!copy || !value) { xenith_release(copy); xenith_map_value_free(map, value); xenith_allocation_failure(); return NULL; }
    XenithMapEntry *entry = &map->entries[map->length++];
    entry->key = copy; entry->key_len = key_len; entry->value = value; entry->hash = 0;
    if (map->index) {
        entry->hash = xenith_hash(key, key_len);
        if (map->length * 4 > map->index_size * 3) xenith_map_make_index(map);
        else { map->index[xenith_map_slot(map, key, key_len, entry->hash)] = (uint32_t)map->length; map->indexed++; }
    }
    return entry;
}
// `map[key] = value`: replaces the value of a key, or adds the key after the others.
void xenith_map_assign(void *raw, const unsigned char *key, int64_t key_len, const void *value, const XenithDescriptor *descriptor) {
    XenithMap *map = raw;
    if (!map || map == &xenith_error_map || xenith_error_pending()) return;
    int64_t position = xenith_map_find(map, key, key_len);
    XenithMapEntry *entry = position < 0 ? xenith_map_add(map, key, key_len) : &map->entries[position];
    if (!entry) return;
    xenith_set_descriptor(map, descriptor);
    xenith_retain_value(descriptor, value);
    if (position >= 0) xenith_release_value(descriptor, entry->value);
    memcpy(entry->value, value, (size_t)map->width);
}
void xenith_map_put(void *raw, int64_t slot, const unsigned char *key, int64_t key_len, const void *value) { XenithMap *map = raw; if (xenith_error_pending() || slot < 0 || slot >= map->length) return; XenithMapEntry *entry = &map->entries[slot]; entry->key = xenith_map_key(key, key_len); if (!entry->key) return; entry->key_len = key_len; entry->value = xenith_map_value_alloc(map); if (!entry->value) { xenith_allocation_failure(); return; } memcpy(entry->value, value, (size_t)map->width); }
typedef struct { const unsigned char *p; int64_t n; } XenithSpan;
static int xenith_span_eq(XenithSpan a, const char *b) { size_t n = strlen(b); return a.n == (int64_t)n && !memcmp(a.p, b, n); }
void xenith_cli_parse(void *raw, void **pos_out, void **opt_out, void **flag_out, unsigned char **err_out, int64_t *err_len) {
    XenithList *args = raw;
    *pos_out = *opt_out = *flag_out = NULL;
    *err_out = xenith_empty_text;
    *err_len = 0;
    if (!args || args->width < 16 || args->length < 0) { xenith_raise("invalid argument list", "XEN300", "CLI Error"); return; }
    XenithSpan *positionals = calloc((size_t)args->length + 1, sizeof(*positionals));
    XenithSpan *keys = calloc((size_t)args->length + 1, sizeof(*keys));
    XenithSpan *values = calloc((size_t)args->length + 1, sizeof(*values));
    XenithSpan *flags = calloc((size_t)args->length + 1, sizeof(*flags));
    if (!positionals || !keys || !values || !flags) { free(positionals); free(keys); free(values); free(flags); xenith_allocation_failure(); return; }
    int64_t positional_count = 0, option_count = 0, flag_count = 0;
    int options_enabled = 1;
    for (int64_t i = args->length ? 1 : 0; i < args->length; i++) {
        unsigned char *text = NULL; int64_t length = 0;
        memcpy(&text, args->data + i * args->width, 8);
        memcpy(&length, args->data + i * args->width + 8, 8);
        XenithSpan arg = {text, length};
        if (!text || length < 0) { xenith_raise("invalid process argument", "XEN300", "CLI Error"); break; }
        if (options_enabled && xenith_span_eq(arg, "--")) { options_enabled = 0; continue; }
        if (!options_enabled || length < 2 || text[0] != '-' || xenith_span_eq(arg, "-")) { positionals[positional_count++] = arg; continue; }
        int is_long = text[1] == '-';
        int64_t key_start = is_long ? 2 : 1;
        int64_t equal = key_start;
        while (equal < length && text[equal] != '=') equal++;
        XenithSpan key = {text + key_start, equal - key_start};
        if (!key.n) { xenith_raise("option name cannot be empty", "XEN300", "CLI Error"); break; }
        if (equal < length) { keys[option_count] = key; values[option_count++] = (XenithSpan){text + equal + 1, length - equal - 1}; continue; }
        if (!is_long && key.n > 1) { for (int64_t j = 0; j < key.n; j++) flags[flag_count++] = (XenithSpan){key.p + j, 1}; continue; }
        if (i + 1 < args->length) {
            unsigned char *next = NULL; int64_t next_length = 0;
            memcpy(&next, args->data + (i + 1) * args->width, 8);
            memcpy(&next_length, args->data + (i + 1) * args->width + 8, 8);
            if (next_length == 0 || next[0] != '-') { keys[option_count] = key; values[option_count++] = (XenithSpan){next, next_length}; i++; continue; }
        }
        flags[flag_count++] = key;
    }
    if (xenith_error_pending()) { free(positionals); free(keys); free(values); free(flags); return; }
    int64_t unique_options = 0;
    for (int64_t i = 0; i < option_count; i++) { int last = 1; for (int64_t j = i + 1; j < option_count; j++) if (keys[i].n == keys[j].n && !memcmp(keys[i].p, keys[j].p, (size_t)keys[i].n)) { last = 0; break; } if (last) unique_options++; }
    XenithList *pos = xenith_list_new(positional_count, 16);
    XenithList *flag_list = xenith_list_new(flag_count, 16);
    XenithMap *option_map = xenith_map_new(unique_options, 16);
    if (xenith_error_pending()) { xenith_release(pos); xenith_release(flag_list); xenith_release(option_map); free(positionals); free(keys); free(values); free(flags); return; }
    xenith_set_descriptor(pos, &xenith_text_elements);
    xenith_set_descriptor(flag_list, &xenith_text_elements);
    xenith_set_descriptor(option_map, &xenith_text_elements);
    for (int64_t i = 0; i < positional_count; i++) xenith_put_text(pos->data + i * 16, positionals[i].p, positionals[i].n);
    for (int64_t i = 0; i < flag_count; i++) xenith_put_text(flag_list->data + i * 16, flags[i].p, flags[i].n);
    int64_t slot = 0;
    for (int64_t i = 0; i < option_count && !xenith_error_pending(); i++) {
        int last = 1; for (int64_t j = i + 1; j < option_count; j++) if (keys[i].n == keys[j].n && !memcmp(keys[i].p, keys[j].p, (size_t)keys[i].n)) { last = 0; break; }
        if (!last) continue;
        unsigned char pair[16];
        xenith_put_text(pair, values[i].p, values[i].n);
        xenith_map_put(option_map, slot++, keys[i].p, keys[i].n, pair);
    }
    free(positionals); free(keys); free(values); free(flags);
    if (xenith_error_pending()) { xenith_release(pos); xenith_release(option_map); xenith_release(flag_list); return; }
    *pos_out = pos; *opt_out = option_map; *flag_out = flag_list;
}
extern char **environ;
static void xenith_io_result(unsigned char **p,int64_t *n){*p=xenith_empty_text;*n=0;}
void xenith_io_read_stdin(unsigned char **out,int64_t *len,unsigned char **err,int64_t *errlen){xenith_io_result(err,errlen);size_t cap=4096,n=0;unsigned char *b=xenith_text_alloc(cap);if(!b){xenith_allocation_failure();*out=xenith_empty_text;*len=0;return;}for(;;){if(n==cap){if(cap>=67108864){xenith_fs_error("stdin exceeds 64 MiB limit",err,errlen);break;}cap*=2;unsigned char *g=xenith_text_grow(b,cap);if(!g){xenith_release(b);xenith_allocation_failure();*out=xenith_empty_text;*len=0;return;}b=g;}size_t got=fread(b+n,1,cap-n,stdin);n+=got;if(!got){if(ferror(stdin)){xenith_fs_error("failed to read stdin",err,errlen);}break;}}*out=b;*len=(int64_t)n;}
void xenith_io_write(FILE *f,const unsigned char *p,int64_t n,unsigned char **err,int64_t *errlen){xenith_io_result(err,errlen);if(n>0){clearerr(f);xenith_print(f,p,n);}if(n<0||ferror(f)||fflush(f)){xenith_fs_error("failed to write output",err,errlen);}}
void xenith_io_write_stdout(const unsigned char *p,int64_t n,unsigned char **e,int64_t *en){xenith_io_write(stdout,p,n,e,en);}
void xenith_io_write_stderr(const unsigned char *p,int64_t n,unsigned char **e,int64_t *en){xenith_io_write(stderr,p,n,e,en);}
typedef struct { int fd; unsigned char **bytes; int64_t *length; size_t capacity; int overflow; } XenithCapture;
static int xenith_capture_append(XenithCapture *capture, const unsigned char *data, size_t length) {
    if (capture->overflow) return 1;
    if ((size_t)*capture->length + length > 67108864) { capture->overflow = 1; return 1; }
    size_t required = (size_t)*capture->length + length;
    if (required > capture->capacity) { size_t capacity = capture->capacity ? capture->capacity : 4096; while (capacity < required) capacity = capacity > 33554432 ? 67108864 : capacity * 2; unsigned char *grown = *capture->bytes ? xenith_text_grow(*capture->bytes, (int64_t)capacity) : xenith_text_alloc((int64_t)capacity); if (!grown) { capture->overflow = 1; return 1; } *capture->bytes = grown; capture->capacity = capacity; }
    if (length) memcpy(*capture->bytes + *capture->length, data, length);
    *capture->length += (int64_t)length;
    return 1;
}
typedef struct { struct pollfd *descriptors; int result; } XenithPoll;
static void xenith_do_poll(void *raw) { XenithPoll *work = raw; do { work->result = poll(work->descriptors, 2, -1); } while (work->result < 0 && errno == EINTR); }
typedef struct { pid_t child, result; int status; } XenithChild;
static void xenith_do_wait(void *raw) { XenithChild *work = raw; do { work->result = waitpid(work->child, &work->status, 0); } while (work->result < 0 && errno == EINTR); }
static int xenith_process_capture(int out_fd, int err_fd, unsigned char **out, int64_t *out_len, unsigned char **err, int64_t *err_len) {
    XenithCapture captures[2] = {{out_fd,out,out_len,0,0},{err_fd,err,err_len,0,0}};
    unsigned char buffer[8192]; int active = 2;
    while (active) {
        struct pollfd descriptors[2];
        for (int i = 0; i < 2; i++) descriptors[i] = (struct pollfd){captures[i].fd, POLLIN | POLLHUP | POLLERR, 0};
        XenithPoll work = {descriptors, 0}; xenith_blocking(xenith_do_poll, &work); int ready = work.result;
        if (ready < 0) { for (int i = 0; i < 2; i++) if (captures[i].fd >= 0) close(captures[i].fd); return 0; }
        for (int i = 0; i < 2; i++) {
            if (captures[i].fd < 0 || !descriptors[i].revents) continue;
            ssize_t count; do { count = read(captures[i].fd, buffer, sizeof(buffer)); } while (count < 0 && errno == EINTR);
            if (count > 0) xenith_capture_append(&captures[i], buffer, (size_t)count);
            else if (count == 0 || (count < 0 && errno != EAGAIN && errno != EWOULDBLOCK)) { close(captures[i].fd); captures[i].fd = -1; active--; if (count < 0) { for (int j = 0; j < 2; j++) if (captures[j].fd >= 0) close(captures[j].fd); return 0; } }
        }
    }
    return !captures[0].overflow && !captures[1].overflow;
}
static void xenith_process_error(unsigned char **error, int64_t *length, const char *message) { xenith_text(message, (int64_t)strlen(message), error, length); }
static void xenith_command_free(char **argv) { for (char **word = argv; *word; word++) free(*word); free(argv); }
// The words of a command as C wants them, or NULL after an error. The first is the program.
static char **xenith_command(const unsigned char *program, int64_t program_len, XenithList *arguments, unsigned char **error, int64_t *error_len) {
    if (!program || program_len <= 0 || program_len > INT32_MAX || memchr(program,0,(size_t)program_len)) { xenith_process_error(error,error_len,"invalid subprocess program name"); return NULL; }
    if (!arguments || arguments->width < 16 || arguments->length < 0) { xenith_process_error(error,error_len,"invalid subprocess argument list"); return NULL; }
    char **argv=calloc((size_t)arguments->length+2,sizeof(char *));
    if(!argv||!(argv[0]=malloc((size_t)program_len+1))){free(argv);xenith_allocation_failure();return NULL;}
    memcpy(argv[0],program,(size_t)program_len);argv[0][program_len]=0;
    int valid=1;
    for(int64_t i=0;i<arguments->length;i++){
        unsigned char *value=NULL;int64_t length=0;memcpy(&value,arguments->data+i*arguments->width,8);memcpy(&length,arguments->data+i*arguments->width+8,8);
        if(length<0||length>INT32_MAX||(!value&&length)||(length&&memchr(value,0,(size_t)length))){valid=0;break;}
        argv[i+1]=malloc((size_t)length+1);if(!argv[i+1]){valid=0;break;}if(length)memcpy(argv[i+1],value,(size_t)length);argv[i+1][length]=0;
    }
    if(!valid){xenith_command_free(argv);if(!xenith_error_pending())xenith_process_error(error,error_len,"invalid or unavailable subprocess argument");return NULL;}
    return argv;
}
void xenith_process_run(const unsigned char *program, int64_t program_len, void *raw, int32_t *status, unsigned char **out, int64_t *out_len, unsigned char **err_out, int64_t *err_len, unsigned char **error, int64_t *error_len) {
    *status=-1; *out=*err_out=*error=xenith_empty_text; *out_len=*err_len=*error_len=0;
    char **argv=xenith_command(program,program_len,raw,error,error_len);
    if(!argv)return;
    int stdout_pipe[2]={-1,-1},stderr_pipe[2]={-1,-1};
    if(pipe(stdout_pipe)||pipe(stderr_pipe)){if(stdout_pipe[0]>=0){close(stdout_pipe[0]);close(stdout_pipe[1]);}if(stderr_pipe[0]>=0){close(stderr_pipe[0]);close(stderr_pipe[1]);}xenith_process_error(error,error_len,"unable to create subprocess pipes");goto cleanup;}
    posix_spawn_file_actions_t actions;int rc=posix_spawn_file_actions_init(&actions);int actions_ready=rc==0;
    if(!rc)rc=posix_spawn_file_actions_adddup2(&actions,stdout_pipe[1],STDOUT_FILENO);
    if(!rc)rc=posix_spawn_file_actions_adddup2(&actions,stderr_pipe[1],STDERR_FILENO);
    if(!rc)rc=posix_spawn_file_actions_addclose(&actions,stdout_pipe[0]);
    if(!rc)rc=posix_spawn_file_actions_addclose(&actions,stderr_pipe[0]);
    pid_t child=-1;if(!rc)rc=posix_spawnp(&child,argv[0],&actions,NULL,argv,environ);
    if(actions_ready)posix_spawn_file_actions_destroy(&actions);
    close(stdout_pipe[1]);close(stderr_pipe[1]);stdout_pipe[1]=stderr_pipe[1]=-1;
    if(rc){close(stdout_pipe[0]);close(stderr_pipe[0]);xenith_process_error(error,error_len,strerror(rc));goto cleanup;}
    *out=NULL;*out_len=0;*err_out=NULL;*err_len=0;
    int captured=xenith_process_capture(stdout_pipe[0],stderr_pipe[0],out,out_len,err_out,err_len);
    if(!*out)*out=xenith_empty_text;if(!*err_out)*err_out=xenith_empty_text;
    XenithChild work={child,0,0};xenith_blocking(xenith_do_wait,&work);int wait_status=work.status;pid_t waited=work.result;
    if(waited<0){xenith_process_error(error,error_len,"unable to wait for subprocess");goto cleanup;}
    *status=WIFEXITED(wait_status)?WEXITSTATUS(wait_status):WIFSIGNALED(wait_status)?128+WTERMSIG(wait_status):-1;
    if(!captured)xenith_process_error(error,error_len,"subprocess output exceeded 64 MiB or could not be read");
cleanup:
    xenith_command_free(argv);
}
// Puts another program in the place of this one. It only comes back when that fails.
void xenith_process_become(const unsigned char *program, int64_t program_len, void *raw, unsigned char **error, int64_t *error_len) {
    *error=xenith_empty_text; *error_len=0;
    char **argv=xenith_command(program,program_len,raw,error,error_len);
    if(!argv)return;
    fflush(NULL);
    // Signals that are ignored or blocked here would stay so in the other program.
    void (*broken_pipe)(int)=signal(SIGPIPE,SIG_DFL);
    sigset_t none,before;sigemptyset(&none);pthread_sigmask(SIG_SETMASK,&none,&before);
    execvp(argv[0],argv);
    int reason=errno;
    pthread_sigmask(SIG_SETMASK,&before,NULL);signal(SIGPIPE,broken_pipe);
    xenith_process_error(error,error_len,strerror(reason));
    xenith_command_free(argv);
}
extern char **environ;
void *xenith_env_vars(void) { int64_t count = 0; for (char **item = environ; item && *item; item++) count++; XenithMap *map = xenith_map_new(count, 16); if (xenith_error_pending()) return map; xenith_set_descriptor(map, &xenith_text_elements); int64_t slot = 0; for (char **item = environ; item && *item; item++, slot++) { unsigned char *equals = (unsigned char *)strchr(*item, '='); if (!equals) continue; int64_t key_len = (int64_t)(equals - (unsigned char *)*item); const unsigned char *key = (const unsigned char *)*item; const unsigned char *value = equals + 1; int64_t value_len = (int64_t)strlen((const char *)value); unsigned char pair[16]; xenith_put_text(pair, value, value_len); xenith_map_put(map, slot, key, key_len, pair); } return map; }
void *xenith_map_at(void *raw, const unsigned char *key, int64_t key_len) { XenithMap *map = raw; if (xenith_error_pending()) return xenith_error_slot; int64_t position = xenith_map_find(map, key, key_len); if (position >= 0) return map->entries[position].value; const unsigned char message[] = "map key not found"; const unsigned char code[] = "XEN004"; const unsigned char name[] = "Index Out of Bounds"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); memset(xenith_error_slot, 0, sizeof(xenith_error_slot)); return xenith_error_slot; }
typedef struct { char *key; int64_t key_len; char *value; int64_t value_len; } XenithConfigEntry;
typedef struct { XenithConfigEntry *entries; int64_t length; int64_t capacity; int closed; } XenithConfig;
static void xenith_config_error(const char *message) { xenith_error_raise((const unsigned char *)message, (int64_t)strlen(message), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Configuration Error", 19); }
static char *xenith_config_copy(const unsigned char *data, int64_t length) { char *copy = malloc((size_t)length + 1); if (!copy) { xenith_allocation_failure(); return NULL; } memcpy(copy, data, (size_t)length); copy[length] = 0; return copy; }
static void xenith_config_trim(char **start, char **end) { while (*start < *end && (**start == ' ' || **start == '\t' || **start == '\r' || **start == '\n')) (*start)++; while (*end > *start && ((*(*end - 1)) == ' ' || (*(*end - 1)) == '\t' || (*(*end - 1)) == '\r' || (*(*end - 1)) == '\n')) (*end)--; }
static int xenith_config_find(XenithConfig *config, const unsigned char *key, int64_t key_len) { for (int64_t i = 0; i < config->length; i++) if (config->entries[i].key_len == key_len && !memcmp(config->entries[i].key, key, (size_t)key_len)) return (int)i; return -1; }
static int xenith_config_set(XenithConfig *config, const unsigned char *key, int64_t key_len, const unsigned char *value, int64_t value_len) { int index = xenith_config_find(config, key, key_len); if (index < 0) { if (config->length == config->capacity) { int64_t capacity = config->capacity ? config->capacity * 2 : 8; XenithConfigEntry *grown = realloc(config->entries, (size_t)capacity * sizeof(XenithConfigEntry)); if (!grown) { xenith_allocation_failure(); return 0; } config->entries = grown; config->capacity = capacity; } index = (int)config->length++; config->entries[index] = (XenithConfigEntry){0}; config->entries[index].key = xenith_config_copy(key, key_len); if (!config->entries[index].key) return 0; config->entries[index].key_len = key_len; } char *copy = xenith_config_copy(value, value_len); if (!copy) return 0; free(config->entries[index].value); config->entries[index].value = copy; config->entries[index].value_len = value_len; return 1; }
int64_t xenith_config_load(const unsigned char *path, int64_t path_len) { XenithConfig *config = calloc(1, sizeof(XenithConfig)); if (!config) { xenith_allocation_failure(); return 0; } char *name = xenith_fs_path(path, path_len); if (!name) { free(config); return 0; } FILE *file = fopen(name, "rb"); free(name); if (!file) { free(config); xenith_config_error("unable to open configuration file"); return 0; } char line[8192]; while (fgets(line, sizeof(line), file)) { char *start = line; char *end = line + strlen(line); xenith_config_trim(&start, &end); if (start == end || *start == '#') continue; char *equals = memchr(start, '=', (size_t)(end - start)); if (!equals) { fclose(file); for (int64_t i = 0; i < config->length; i++) { free(config->entries[i].key); free(config->entries[i].value); } free(config->entries); free(config); xenith_config_error("configuration entries must use KEY=VALUE"); return 0; } char *key_start = start; char *key_end = equals; char *value_start = equals + 1; char *value_end = end; xenith_config_trim(&key_start, &key_end); xenith_config_trim(&value_start, &value_end); if (key_start == key_end) { xenith_config_error("configuration keys cannot be empty"); fclose(file); return 0; } if (value_end - value_start >= 2 && ((value_start[0] == '"' && value_end[-1] == '"') || (value_start[0] == '\'' && value_end[-1] == '\''))) { value_start++; value_end--; } if (!xenith_config_set(config, (unsigned char *)key_start, key_end - key_start, (unsigned char *)value_start, value_end - value_start)) { fclose(file); return 0; } } fclose(file); return (int64_t)(intptr_t)config; }
static const unsigned char *xenith_config_value(XenithConfig *config, const unsigned char *key, int64_t key_len, int64_t *value_len) { char *name = xenith_config_copy(key, key_len); if (!name) return NULL; const char *environment = getenv(name); if (environment) { *value_len = (int64_t)strlen(environment); free(name); return (const unsigned char *)environment; } free(name); int index = xenith_config_find(config, key, key_len); if (index < 0) { *value_len = 0; return NULL; } *value_len = config->entries[index].value_len; return (const unsigned char *)config->entries[index].value; }
void xenith_config_get_string(int64_t raw, const unsigned char *key, int64_t key_len, const unsigned char *fallback, int64_t fallback_len, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; XenithConfig *config = (XenithConfig *)(intptr_t)raw; if (!config || config->closed) { xenith_config_error("configuration handle is closed"); return; } int64_t length = 0; const unsigned char *value = xenith_config_value(config, key, key_len, &length); if (!value) { value = fallback; length = fallback_len; } xenith_text(value, length, out, out_len); }
void xenith_config_required(int64_t raw, const unsigned char *key, int64_t key_len, unsigned char **out, int64_t *out_len) { xenith_config_get_string(raw, key, key_len, xenith_empty_text, 0, out, out_len); if (!xenith_error_pending() && *out_len == 0) xenith_config_error("required configuration value is missing"); }
int64_t xenith_config_parse_integer(XenithConfig *config, const unsigned char *key, int64_t key_len, int64_t fallback, int bits) { int64_t length = 0; const unsigned char *value = xenith_config_value(config, key, key_len, &length); if (!value) return fallback; char buffer[128]; if (length <= 0 || length >= (int64_t)sizeof(buffer)) { xenith_config_error("configuration integer is invalid"); return 0; } memcpy(buffer, value, (size_t)length); buffer[length] = 0; char *end = NULL; long long parsed = strtoll(buffer, &end, 10); if (!end || *end) { xenith_config_error("configuration integer is invalid"); return 0; } if ((bits == 32 && (parsed < INT32_MIN || parsed > INT32_MAX))) { xenith_config_error("configuration i32 is out of range"); return 0; } return (int64_t)parsed; }
int32_t xenith_config_get_i32(int64_t raw, const unsigned char *key, int64_t key_len, int32_t fallback) { XenithConfig *config = (XenithConfig *)(intptr_t)raw; if (!config || config->closed) { xenith_config_error("configuration handle is closed"); return 0; } return (int32_t)xenith_config_parse_integer(config, key, key_len, fallback, 32); }
int64_t xenith_config_get_i64(int64_t raw, const unsigned char *key, int64_t key_len, int64_t fallback) { XenithConfig *config = (XenithConfig *)(intptr_t)raw; if (!config || config->closed) { xenith_config_error("configuration handle is closed"); return 0; } return xenith_config_parse_integer(config, key, key_len, fallback, 64); }
int8_t xenith_config_get_bool(int64_t raw, const unsigned char *key, int64_t key_len, int8_t fallback) { XenithConfig *config = (XenithConfig *)(intptr_t)raw; if (!config || config->closed) { xenith_config_error("configuration handle is closed"); return 0; } int64_t length = 0; const unsigned char *value = xenith_config_value(config, key, key_len, &length); if (!value) return fallback; if ((length == 4 && !memcmp(value, "true", 4)) || (length == 1 && value[0] == '1')) return 1; if ((length == 5 && !memcmp(value, "false", 5)) || (length == 1 && value[0] == '0')) return 0; xenith_config_error("configuration boolean must be true, false, 1, or 0"); return 0; }
void xenith_config_close(int64_t raw) { XenithConfig *config = (XenithConfig *)(intptr_t)raw; if (!config || config->closed) return; for (int64_t i = 0; i < config->length; i++) { free(config->entries[i].key); free(config->entries[i].value); } free(config->entries); config->entries = NULL; config->length = 0; config->closed = 1; }
typedef struct XenithDbStore XenithDbStore;
struct XenithDbStore { sqlite3 *database; char *table; };
// The calls that can take long go through tasks.c.
static int xenith_sqlite_step(sqlite3_stmt *);
static int xenith_sqlite_exec(sqlite3 *, const char *, void *, void *, char **);
static int xenith_sqlite_table(sqlite3 *, const char *, char ***, int *, int *, char **);
static int xenith_sqlite_prepare(sqlite3 *, const char *, int, sqlite3_stmt **, const char **);
static int xenith_sqlite_close(sqlite3 *);
static int xenith_sqlite_finalize(sqlite3_stmt *);
static int xenith_sqlite_open(const char *, sqlite3 **);
#define sqlite3_step(...) xenith_sqlite_step(__VA_ARGS__)
#define sqlite3_exec(...) xenith_sqlite_exec(__VA_ARGS__)
#define sqlite3_get_table(...) xenith_sqlite_table(__VA_ARGS__)
#define sqlite3_prepare_v2(...) xenith_sqlite_prepare(__VA_ARGS__)
#define sqlite3_close(...) xenith_sqlite_close(__VA_ARGS__)
#define sqlite3_finalize(...) xenith_sqlite_finalize(__VA_ARGS__)
#define sqlite3_open(...) xenith_sqlite_open(__VA_ARGS__)
static void xenith_json_append(char **out, int64_t *length, int64_t *capacity, const char *text);
static int xenith_db_identifier(const unsigned char *value, int64_t length) { if (length <= 0 || length > 128) return 0; for (int64_t i = 0; i < length; i++) if (!((value[i] >= 'a' && value[i] <= 'z') || (value[i] >= 'A' && value[i] <= 'Z') || (value[i] >= '0' && value[i] <= '9') || value[i] == '_')) return 0; return 1; }
int64_t xenith_db_map_i64(void *raw, const unsigned char *key, int64_t key_len) { void *value = xenith_map_at(raw, key, key_len); if (xenith_error_pending()) return 0; int64_t value_len = 0; memcpy(&value_len, (unsigned char *)value + 8, 8); char buffer[64]; if (value_len <= 0 || value_len >= (int64_t)sizeof(buffer)) { xenith_raise("database value is not an integer", "XEN300", "Database Error"); return 0; } memcpy(buffer, *(unsigned char **)value, (size_t)value_len); buffer[value_len] = 0; char *end = NULL; long long result = strtoll(buffer, &end, 10); if (!end || *end) { xenith_raise("database value is not an integer", "XEN300", "Database Error"); return 0; } return (int64_t)result; }
int8_t xenith_db_map_bool(void *raw, const unsigned char *key, int64_t key_len) { void *value = xenith_map_at(raw, key, key_len); if (xenith_error_pending()) return 0; int64_t value_len = 0; memcpy(&value_len, (unsigned char *)value + 8, 8); unsigned char *text = *(unsigned char **)value; if ((value_len == 1 && text[0] == '1') || (value_len == 4 && !memcmp(text, "true", 4))) return 1; if ((value_len == 1 && text[0] == '0') || (value_len == 5 && !memcmp(text, "false", 5))) return 0; xenith_raise("database value is not a boolean", "XEN300", "Database Error"); return 0; }
void xenith_db_map_string(void *raw, const unsigned char *key, int64_t key_len, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; void *value = xenith_map_at(raw, key, key_len); if (xenith_error_pending()) return; memcpy(out, value, 8); memcpy(out_len, (unsigned char *)value + 8, 8); xenith_retain(*out); }
void *xenith_bytes_new(const unsigned char *data, int64_t length);
void *xenith_db_map_bytes(void *raw, const unsigned char *key, int64_t key_len) { unsigned char *value = xenith_empty_text; int64_t length = 0; xenith_db_map_string(raw, key, key_len, &value, &length); if (xenith_error_pending()) return xenith_list_new(0, 1); void *bytes = xenith_bytes_new(value, length); xenith_release(value); return bytes; }
int64_t xenith_db_insert(int64_t handle, void *raw) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; XenithMap *map = raw; if (!store || !store->database || !map || !sqlite3_exec) { xenith_raise("database store is closed", "XEN300", "Database Error"); return 0; } int64_t capacity = 256, length = 0; char *query = (char *)xenith_text_alloc(capacity); if (!query) { xenith_allocation_failure(); return 0; } query[0] = 0; xenith_json_append(&query, &length, &capacity, "INSERT INTO \""); xenith_json_append(&query, &length, &capacity, store->table); xenith_json_append(&query, &length, &capacity, "\" ("); for (int64_t i = 0; i < map->length; i++) { if (i) xenith_json_append(&query, &length, &capacity, ", "); char *key = (char *)map->entries[i].key; for (int64_t j = 0; j < map->entries[i].key_len; j++) if (!((key[j] >= 'a' && key[j] <= 'z') || (key[j] >= 'A' && key[j] <= 'Z') || (key[j] >= '0' && key[j] <= '9') || key[j] == '_')) { xenith_release(query); xenith_raise("invalid database column name", "XEN300", "Database Error"); return 0; } xenith_json_append(&query, &length, &capacity, "\""); xenith_json_append(&query, &length, &capacity, key); xenith_json_append(&query, &length, &capacity, "\""); } xenith_json_append(&query, &length, &capacity, ") VALUES ("); for (int64_t i = 0; i < map->length; i++) { if (i) xenith_json_append(&query, &length, &capacity, ", "); void *value = map->entries[i].value; unsigned char *text = *(unsigned char **)value; int64_t text_len = 0; memcpy(&text_len, (unsigned char *)value + 8, 8); xenith_json_append(&query, &length, &capacity, "'"); for (int64_t j = 0; j < text_len; j++) { char character[3] = {text[j], 0, 0}; if (text[j] == '\'') xenith_json_append(&query, &length, &capacity, "''"); else xenith_json_append(&query, &length, &capacity, character); } xenith_json_append(&query, &length, &capacity, "'"); } xenith_json_append(&query, &length, &capacity, ")"); char *message = NULL; int result = sqlite3_exec(store->database, query, NULL, NULL, &message); xenith_release(query); if (result != SQLITE_OK) { const char *detail = message ? message : "database insert failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); return 0; } return sqlite3_last_insert_rowid ? (int64_t)sqlite3_last_insert_rowid(store->database) : 0; }
void xenith_db_delete(int64_t handle, int64_t id, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_exec) { xenith_fs_error("database store is closed", error, error_len); return; } char query[256]; snprintf(query, sizeof(query), "DELETE FROM \"%s\" WHERE \"id\" = %lld", store->table, (long long)id); char *message = NULL; int result = sqlite3_exec(store->database, query, NULL, NULL, &message); if (result != SQLITE_OK) { const char *detail = message ? message : "database delete failed"; xenith_fs_error(detail, error, error_len); if (message && sqlite3_free) sqlite3_free(message); } }
void xenith_db_update(int64_t handle, int64_t id, void *raw, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; XenithMap *map = raw; if (!store || !store->database || !map || !sqlite3_exec) { xenith_fs_error("database store is closed", error, error_len); return; } if (map->length <= 0) { xenith_fs_error("database update requires at least one column", error, error_len); return; } int64_t capacity = 256, length = 0; char *query = (char *)xenith_text_alloc(capacity); if (!query) { xenith_allocation_failure(); return; } query[0] = 0; xenith_json_append(&query, &length, &capacity, "UPDATE \""); xenith_json_append(&query, &length, &capacity, store->table); xenith_json_append(&query, &length, &capacity, "\" SET "); for (int64_t i = 0; i < map->length; i++) { if (i) xenith_json_append(&query, &length, &capacity, ", "); char *key = (char *)map->entries[i].key; for (int64_t j = 0; j < map->entries[i].key_len; j++) if (!((key[j] >= 'a' && key[j] <= 'z') || (key[j] >= 'A' && key[j] <= 'Z') || (key[j] >= '0' && key[j] <= '9') || key[j] == '_')) { xenith_release(query); xenith_fs_error("invalid database column name", error, error_len); return; } xenith_json_append(&query, &length, &capacity, "\""); xenith_json_append(&query, &length, &capacity, key); xenith_json_append(&query, &length, &capacity, "\" = '"); void *value = map->entries[i].value; unsigned char *text = *(unsigned char **)value; int64_t text_len = 0; memcpy(&text_len, (unsigned char *)value + 8, 8); for (int64_t j = 0; j < text_len; j++) { char character[3] = {text[j], 0, 0}; if (text[j] == '\'') xenith_json_append(&query, &length, &capacity, "''"); else xenith_json_append(&query, &length, &capacity, character); } xenith_json_append(&query, &length, &capacity, "'"); } char id_text[64]; snprintf(id_text, sizeof(id_text), " WHERE \"id\" = %lld", (long long)id); xenith_json_append(&query, &length, &capacity, id_text); char *message = NULL; int result = sqlite3_exec(store->database, query, NULL, NULL, &message); xenith_release(query); if (result != SQLITE_OK) { const char *detail = message ? message : "database update failed"; xenith_fs_error(detail, error, error_len); if (message && sqlite3_free) sqlite3_free(message); } }
void *xenith_bytes_new(const unsigned char *data, int64_t length) { XenithList *bytes = xenith_list_new(length, 1); if (xenith_error_pending()) return bytes; memcpy(bytes->data, data, (size_t)length); return bytes; }
void xenith_env_get(const unsigned char *key, int64_t key_len, unsigned char **value, int64_t *value_len, int8_t *found) { *value = xenith_empty_text; *value_len = 0; *found = 0; char *name = xenith_fs_path(key, key_len); if (!name) return; const char *raw = getenv(name); free(name); if (!raw) return; xenith_text(raw, (int64_t)strlen(raw), value, value_len); *found = 1; }
void xenith_env_set(const unsigned char *key, int64_t key_len, const unsigned char *value, int64_t value_len) { char *name = xenith_fs_path(key, key_len); char *text = xenith_fs_path(value, value_len); if (!name || !text) { free(name); free(text); return; } setenv(name, text, 1); free(name); free(text); }
void xenith_env_unset(const unsigned char *key, int64_t key_len) { char *name = xenith_fs_path(key, key_len); if (!name) return; unsetenv(name); free(name); }
void xenith_env_cwd(unsigned char **value, int64_t *value_len, unsigned char **error, int64_t *error_len) { *value = xenith_empty_text; *value_len = 0; *error = xenith_empty_text; *error_len = 0; char buffer[4096]; if (!getcwd((char *)buffer, sizeof(buffer))) { xenith_fs_error("unable to determine current directory", error, error_len); return; } xenith_text(buffer, (int64_t)strlen(buffer), value, value_len); }
// macOS has no /proc, but libSystem keeps the arguments main received.
#if defined(__APPLE__)
void *xenith_env_args(void) { int count = *_NSGetArgc(); char **arguments = *_NSGetArgv(); XenithList *list = xenith_list_new(count, 16); if (xenith_error_pending()) return list; xenith_set_descriptor(list, &xenith_text_elements); for (int64_t slot = 0; slot < count; slot++) xenith_put_text(list->data + slot * 16, arguments[slot], (int64_t)strlen(arguments[slot])); return list; }
#else
void *xenith_env_args(void) { FILE *file = fopen("/proc/self/cmdline", "rb"); if (!file) return xenith_list_new(0, 16); unsigned char buffer[65536]; size_t length = fread(buffer, 1, sizeof(buffer), file); fclose(file); int64_t count = 0; for (size_t i = 0; i < length; i++) if (buffer[i] == 0) count++; XenithList *list = xenith_list_new(count, 16); if (xenith_error_pending()) return list; xenith_set_descriptor(list, &xenith_text_elements); size_t start = 0; int64_t slot = 0; for (size_t i = 0; i <= length && slot < count; i++) if (i == length || buffer[i] == 0) { xenith_put_text(list->data + slot * 16, buffer + start, (int64_t)(i - start)); slot++; start = i + 1; } return list; }
#endif
void xenith_env_exit(int32_t code) { exit(code); }
int64_t xenith_db_open(const unsigned char *path, int64_t path_len) { if (!sqlite3_open) { const unsigned char message[] = "SQLite support is unavailable in this executable"; xenith_error_raise(message, sizeof(message) - 1, (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); return 0; } char *name = xenith_fs_path(path, path_len); if (!name) return 0; sqlite3 *database = NULL; int result = sqlite3_open(name, &database); free(name); if (result != SQLITE_OK) { const char *message = database && sqlite3_errmsg ? sqlite3_errmsg(database) : "unable to open database"; xenith_error_raise((const unsigned char *)message, (int64_t)strlen(message), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (database && sqlite3_close) sqlite3_close(database); return 0; } return (int64_t)(intptr_t)database; }
void xenith_db_exec(int64_t handle, const unsigned char *sql, int64_t sql_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; sqlite3 *database = (sqlite3 *)(intptr_t)handle; if (!database) { xenith_fs_error("database handle is closed", error, error_len); return; } if (!sqlite3_exec) { xenith_fs_error("SQLite support is unavailable in this executable", error, error_len); return; } char *query = xenith_fs_path(sql, sql_len); if (!query) return; char *message = NULL; int result = sqlite3_exec(database, query, NULL, NULL, &message); free(query); if (result != SQLITE_OK) { const char *detail = message ? message : (sqlite3_errmsg ? sqlite3_errmsg(database) : "database error"); xenith_fs_error(detail, error, error_len); if (message && sqlite3_free) sqlite3_free(message); } }
static int xenith_db_error_contains(const unsigned char *value, int64_t value_len, const char *needle) { int64_t needle_len = (int64_t)strlen(needle); if (needle_len <= 0 || value_len < needle_len) return 0; for (int64_t i = 0; i + needle_len <= value_len; i++) if (!memcmp(value + i, needle, (size_t)needle_len)) return 1; return 0; }
static void xenith_db_error_classify(const unsigned char *value, int64_t value_len, const char **code, const char **message) { if (xenith_db_error_contains(value, value_len, "constraint") || xenith_db_error_contains(value, value_len, "UNIQUE")) { *code = "conflict"; *message = "database constraint violated"; } else if (xenith_db_error_contains(value, value_len, "no such table") || xenith_db_error_contains(value, value_len, "not found")) { *code = "not_found"; *message = "database record not found"; } else if (xenith_db_error_contains(value, value_len, "locked") || xenith_db_error_contains(value, value_len, "busy") || xenith_db_error_contains(value, value_len, "pool")) { *code = "unavailable"; *message = "database temporarily unavailable"; } else if (xenith_db_error_contains(value, value_len, "invalid") || xenith_db_error_contains(value, value_len, "unsupported")) { *code = "invalid_input"; *message = "invalid database operation"; } else { *code = "database_error"; *message = "database operation failed"; } }
void xenith_db_error_detail(const unsigned char *value, int64_t value_len, unsigned char **code, int64_t *code_len, unsigned char **message, int64_t *message_len) { const char *classified_code = "database_error"; const char *classified_message = "database operation failed"; xenith_db_error_classify(value, value_len, &classified_code, &classified_message); xenith_fs_error(classified_code, code, code_len); xenith_fs_error(classified_message, message, message_len); }
static void xenith_db_transaction(int64_t handle, const char *sql, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; sqlite3 *database = (sqlite3 *)(intptr_t)handle; if (!database || !sqlite3_exec) { xenith_fs_error("database handle is closed", error, error_len); return; } char *message = NULL; int result = sqlite3_exec(database, sql, NULL, NULL, &message); if (result != SQLITE_OK) { const char *detail = message ? message : (sqlite3_errmsg ? sqlite3_errmsg(database) : "database transaction failed"); xenith_fs_error(detail, error, error_len); if (message && sqlite3_free) sqlite3_free(message); } }
void xenith_db_begin(int64_t handle, unsigned char **error, int64_t *error_len) { xenith_db_transaction(handle, "BEGIN", error, error_len); }
void xenith_db_commit(int64_t handle, unsigned char **error, int64_t *error_len) { xenith_db_transaction(handle, "COMMIT", error, error_len); }
void xenith_db_rollback(int64_t handle, unsigned char **error, int64_t *error_len) { xenith_db_transaction(handle, "ROLLBACK", error, error_len); }
int64_t xenith_db_store(int64_t handle, const unsigned char *table, int64_t table_len) { if (!handle || !sqlite3_get_table) { xenith_raise("SQLite support is unavailable in this executable", "XEN300", "Database Error"); return 0; } if (table_len <= 0 || table_len > 128) { xenith_raise("invalid database table name", "XEN300", "Database Error"); return 0; } for (int64_t i = 0; i < table_len; i++) if (!((table[i] >= 'a' && table[i] <= 'z') || (table[i] >= 'A' && table[i] <= 'Z') || (table[i] >= '0' && table[i] <= '9') || table[i] == '_')) { xenith_raise("invalid database table name", "XEN300", "Database Error"); return 0; } XenithDbStore *store = calloc(1, sizeof(XenithDbStore)); if (!store) { xenith_allocation_failure(); return 0; } store->table = malloc((size_t)table_len + 1); if (!store->table) { free(store); xenith_allocation_failure(); return 0; } memcpy(store->table, table, (size_t)table_len); store->table[table_len] = 0; store->database = (sqlite3 *)(intptr_t)handle; return (int64_t)(intptr_t)store; }
static void xenith_json_append(char **out, int64_t *length, int64_t *capacity, const char *text) { int64_t add = (int64_t)strlen(text); if (*length > INT64_MAX - add - 1) { xenith_allocation_failure(); return; } while (*length + add + 1 > *capacity) { *capacity *= 2; char *grown = xenith_text_grow(*out, *capacity); if (!grown) { xenith_allocation_failure(); return; } *out = grown; } memcpy(*out + *length, text, (size_t)add); *length += add; (*out)[*length] = 0; }
void xenith_db_find(int64_t handle, int64_t id, unsigned char **data, int64_t *data_len, unsigned char **error, int64_t *error_len) { *data = xenith_empty_text; *data_len = 0; *error = xenith_empty_text; *error_len = 0; XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database) { xenith_fs_error("database store is closed", error, error_len); return; } char query[256]; snprintf(query, sizeof(query), "SELECT * FROM \"%s\" WHERE \"id\" = %lld LIMIT 1", store->table, (long long)id); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); if (result != SQLITE_OK) { xenith_fs_error(message ? message : "database query failed", error, error_len); if (message && sqlite3_free) sqlite3_free(message); return; } if (rows == 0) { if (sqlite3_free_table) sqlite3_free_table(table); xenith_fs_error("record not found", error, error_len); return; } int64_t capacity = 256, length = 0; char *json = (char *)xenith_text_alloc(capacity); if (!json) { if (sqlite3_free_table) sqlite3_free_table(table); xenith_allocation_failure(); return; } json[0] = 0; xenith_json_append(&json, &length, &capacity, "{"); for (int column = 0; column < columns; column++) { if (column) xenith_json_append(&json, &length, &capacity, ","); xenith_json_append(&json, &length, &capacity, "\""); xenith_json_append(&json, &length, &capacity, table[column] ? table[column] : ""); xenith_json_append(&json, &length, &capacity, "\":\""); xenith_json_append(&json, &length, &capacity, table[columns + column] ? table[columns + column] : ""); xenith_json_append(&json, &length, &capacity, "\""); } xenith_json_append(&json, &length, &capacity, "}"); if (sqlite3_free_table) sqlite3_free_table(table); if (xenith_error_pending()) { xenith_release(json); return; } *data = (unsigned char *)json; *data_len = length; }
static XenithMap *xenith_db_map_from_row(char **table, int columns, int row) { XenithMap *map = xenith_map_new(columns, 16); if (xenith_error_pending()) return NULL; xenith_set_descriptor(map, &xenith_text_elements); for (int column = 0; column < columns; column++) { const char *key = table[column] ? table[column] : ""; const char *value = table[(row + 1) * columns + column] ? table[(row + 1) * columns + column] : ""; unsigned char pair[16]; xenith_put_text(pair, value, (int64_t)strlen(value)); xenith_map_put(map, column, (const unsigned char *)key, (int64_t)strlen(key), pair); if (xenith_error_pending()) { xenith_release(map); return NULL; } } return map; }
void *xenith_db_find_map(int64_t handle, int64_t id) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return NULL; } char query[256]; snprintf(query, sizeof(query), "SELECT * FROM \"%s\" WHERE \"id\" = %lld LIMIT 1", store->table, (long long)id); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); if (result != SQLITE_OK || rows == 0) { const char *detail = result == SQLITE_OK ? "record not found" : (message ? message : "database query failed"); xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return NULL; } XenithMap *map = xenith_db_map_from_row(table, columns, 0); if (sqlite3_free_table) sqlite3_free_table(table); return map; }
void *xenith_db_all(int64_t handle) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return xenith_list_new(0, 8); } char query[256]; snprintf(query, sizeof(query), "SELECT * FROM \"%s\"", store->table); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); if (result != SQLITE_OK) { const char *detail = message ? message : "database query failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(rows, 8); if (xenith_error_pending()) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } xenith_set_descriptor(list, &xenith_object_elements); for (int row = 0; row < rows; row++) { XenithMap *map = xenith_db_map_from_row(table, columns, row); if (!map) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } memcpy(list->data + (int64_t)row * 8, &map, 8); } if (table && sqlite3_free_table) sqlite3_free_table(table); return list; }
void *xenith_db_filter(int64_t handle, const unsigned char *column, int64_t column_len, const unsigned char *value, int64_t value_len) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return xenith_list_new(0, 8); } if (column_len <= 0 || column_len > 128) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } for (int64_t i = 0; i < column_len; i++) if (!((column[i] >= 'a' && column[i] <= 'z') || (column[i] >= 'A' && column[i] <= 'Z') || (column[i] >= '0' && column[i] <= '9') || column[i] == '_')) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } int64_t capacity = 256, length = 0; char *query = (char *)xenith_text_alloc(capacity); if (!query) { xenith_allocation_failure(); return xenith_list_new(0, 8); } query[0] = 0; xenith_json_append(&query, &length, &capacity, "SELECT * FROM \""); xenith_json_append(&query, &length, &capacity, store->table); xenith_json_append(&query, &length, &capacity, "\" WHERE \""); char *column_copy = malloc((size_t)column_len + 1); if (!column_copy) { xenith_release(query); xenith_allocation_failure(); return xenith_list_new(0, 8); } memcpy(column_copy, column, (size_t)column_len); column_copy[column_len] = 0; xenith_json_append(&query, &length, &capacity, column_copy); free(column_copy); xenith_json_append(&query, &length, &capacity, "\" = '"); for (int64_t i = 0; i < value_len; i++) { char character[3] = {value[i], 0, 0}; if (value[i] == '\'') xenith_json_append(&query, &length, &capacity, "''"); else xenith_json_append(&query, &length, &capacity, character); } xenith_json_append(&query, &length, &capacity, "'"); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); xenith_release(query); if (result != SQLITE_OK) { const char *detail = message ? message : "database query failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(rows, 8); if (xenith_error_pending()) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } xenith_set_descriptor(list, &xenith_object_elements); for (int row = 0; row < rows; row++) { XenithMap *map = xenith_db_map_from_row(table, columns, row); if (!map) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } memcpy(list->data + (int64_t)row * 8, &map, 8); } if (table && sqlite3_free_table) sqlite3_free_table(table); return list; }
void *xenith_db_order(int64_t handle, const unsigned char *column, int64_t column_len, int8_t descending) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return xenith_list_new(0, 8); } if (column_len <= 0 || column_len > 128) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } for (int64_t i = 0; i < column_len; i++) if (!((column[i] >= 'a' && column[i] <= 'z') || (column[i] >= 'A' && column[i] <= 'Z') || (column[i] >= '0' && column[i] <= '9') || column[i] == '_')) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } char query[512]; char column_name[130]; memcpy(column_name, column, (size_t)column_len); column_name[column_len] = 0; snprintf(query, sizeof(query), "SELECT * FROM \"%s\" ORDER BY \"%s\" %s", store->table, column_name, descending ? "DESC" : "ASC"); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); if (result != SQLITE_OK) { const char *detail = message ? message : "database query failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(rows, 8); if (xenith_error_pending()) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } xenith_set_descriptor(list, &xenith_object_elements); for (int row = 0; row < rows; row++) { XenithMap *map = xenith_db_map_from_row(table, columns, row); if (!map) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } memcpy(list->data + (int64_t)row * 8, &map, 8); } if (table && sqlite3_free_table) sqlite3_free_table(table); return list; }
void *xenith_db_page(int64_t handle, int64_t limit, int64_t offset) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return xenith_list_new(0, 8); } if (limit < 0 || offset < 0) { xenith_raise("database page bounds must be non-negative", "XEN300", "Database Error"); return xenith_list_new(0, 8); } char query[512]; snprintf(query, sizeof(query), "SELECT * FROM \"%s\" LIMIT %lld OFFSET %lld", store->table, (long long)limit, (long long)offset); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); if (result != SQLITE_OK) { const char *detail = message ? message : "database query failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(rows, 8); if (xenith_error_pending()) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } xenith_set_descriptor(list, &xenith_object_elements); for (int row = 0; row < rows; row++) { XenithMap *map = xenith_db_map_from_row(table, columns, row); if (!map) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } memcpy(list->data + (int64_t)row * 8, &map, 8); } if (table && sqlite3_free_table) sqlite3_free_table(table); return list; }
void *xenith_db_query(int64_t handle, const unsigned char *filter_column, int64_t filter_column_len, const unsigned char *filter_value, int64_t filter_value_len, const unsigned char *order_column, int64_t order_column_len, int8_t descending, int64_t limit, int64_t offset) { XenithDbStore *store = (XenithDbStore *)(intptr_t)handle; if (!store || !store->database || !sqlite3_get_table) { xenith_raise("database store is closed", "XEN300", "Database Error"); return xenith_list_new(0, 8); } if (limit < 0 || offset < 0) { xenith_raise("database query bounds must be non-negative", "XEN300", "Database Error"); return xenith_list_new(0, 8); } if (filter_column_len > 128 || order_column_len > 128) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } for (int which = 0; which < 2; which++) { const unsigned char *column = which ? order_column : filter_column; int64_t length = which ? order_column_len : filter_column_len; for (int64_t i = 0; i < length; i++) if (!((column[i] >= 'a' && column[i] <= 'z') || (column[i] >= 'A' && column[i] <= 'Z') || (column[i] >= '0' && column[i] <= '9') || column[i] == '_')) { xenith_raise("invalid database column name", "XEN300", "Database Error"); return xenith_list_new(0, 8); } } int64_t capacity = 512, length = 0; char *query = (char *)xenith_text_alloc(capacity); if (!query) { xenith_allocation_failure(); return xenith_list_new(0, 8); } query[0] = 0; xenith_json_append(&query, &length, &capacity, "SELECT * FROM \""); xenith_json_append(&query, &length, &capacity, store->table); xenith_json_append(&query, &length, &capacity, "\""); if (filter_column_len > 0) { xenith_json_append(&query, &length, &capacity, " WHERE \""); char *column_copy = malloc((size_t)filter_column_len + 1); if (!column_copy) { xenith_release(query); xenith_allocation_failure(); return xenith_list_new(0, 8); } memcpy(column_copy, filter_column, (size_t)filter_column_len); column_copy[filter_column_len] = 0; xenith_json_append(&query, &length, &capacity, column_copy); free(column_copy); xenith_json_append(&query, &length, &capacity, "\" = '"); for (int64_t i = 0; i < filter_value_len; i++) { char character[3] = {filter_value[i], 0, 0}; if (filter_value[i] == '\'') xenith_json_append(&query, &length, &capacity, "''"); else xenith_json_append(&query, &length, &capacity, character); } xenith_json_append(&query, &length, &capacity, "'"); } if (order_column_len > 0) { xenith_json_append(&query, &length, &capacity, " ORDER BY \""); char *column_copy = malloc((size_t)order_column_len + 1); if (!column_copy) { xenith_release(query); xenith_allocation_failure(); return xenith_list_new(0, 8); } memcpy(column_copy, order_column, (size_t)order_column_len); column_copy[order_column_len] = 0; xenith_json_append(&query, &length, &capacity, column_copy); free(column_copy); xenith_json_append(&query, &length, &capacity, descending ? "\" DESC" : "\" ASC"); } char bounds[96]; snprintf(bounds, sizeof(bounds), " LIMIT %lld OFFSET %lld", (long long)limit, (long long)offset); xenith_json_append(&query, &length, &capacity, bounds); char **table = NULL; int rows = 0, columns = 0; char *message = NULL; int result = sqlite3_get_table(store->database, query, &table, &rows, &columns, &message); xenith_release(query); if (result != SQLITE_OK) { const char *detail = message ? message : "database query failed"; xenith_error_raise((const unsigned char *)detail, (int64_t)strlen(detail), (const unsigned char *)"XEN300", 6, (const unsigned char *)"Database Error", 14); if (message && sqlite3_free) sqlite3_free(message); if (table && sqlite3_free_table) sqlite3_free_table(table); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(rows, 8); if (xenith_error_pending()) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } xenith_set_descriptor(list, &xenith_object_elements); for (int row = 0; row < rows; row++) { XenithMap *map = xenith_db_map_from_row(table, columns, row); if (!map) { if (table && sqlite3_free_table) sqlite3_free_table(table); return list; } memcpy(list->data + (int64_t)row * 8, &map, 8); } if (table && sqlite3_free_table) sqlite3_free_table(table); return list; }
int32_t xenith_db_map_i32(void *raw, const unsigned char *key, int64_t key_len) { int64_t value = xenith_db_map_i64(raw, key, key_len); if (xenith_error_pending()) return 0; if (value < INT32_MIN || value > INT32_MAX) { xenith_raise("database value is outside the i32 range", "XEN300", "Database Error"); return 0; } return (int32_t)value; }
static void xenith_db_map_set_text(void *raw, const unsigned char *key, int64_t key_len, const unsigned char *text, int64_t text_len) { XenithMap *map = raw; int64_t i = xenith_map_find(map, key, key_len); if (i >= 0) { unsigned char *old; memcpy(&old, map->entries[i].value, 8); xenith_put_text(map->entries[i].value, text, text_len); xenith_release(old); return; } xenith_raise("database row is missing field", "XEN300", "Database Error"); }
void xenith_db_set_i32(void *raw, const unsigned char *key, int64_t key_len, int32_t value) { char text[32]; int length = snprintf(text, sizeof(text), "%d", value); xenith_db_map_set_text(raw, key, key_len, (const unsigned char *)text, length); }
void xenith_db_set_i64(void *raw, const unsigned char *key, int64_t key_len, int64_t value) { char text[64]; int length = snprintf(text, sizeof(text), "%lld", (long long)value); xenith_db_map_set_text(raw, key, key_len, (const unsigned char *)text, length); }
void xenith_db_set_bool(void *raw, const unsigned char *key, int64_t key_len, int8_t value) { const unsigned char *text = value ? (const unsigned char *)"true" : (const unsigned char *)"false"; xenith_db_map_set_text(raw, key, key_len, text, value ? 4 : 5); }
void xenith_db_set_string(void *raw, const unsigned char *key, int64_t key_len, const unsigned char *text, int64_t text_len) { xenith_db_map_set_text(raw, key, key_len, text, text_len); }
void xenith_db_close(int64_t handle) { if (handle && sqlite3_close) sqlite3_close((sqlite3 *)(intptr_t)handle); }
static void xenith_db_statement_error(void) { xenith_raise("SQLite prepared statement operation failed", "XEN300", "Database Error"); }
// What SQLite says about the last operation, such as `UNIQUE constraint failed: users.email`.
static void xenith_db_error(sqlite3 *database) { const char *message = database && sqlite3_errmsg ? sqlite3_errmsg(database) : NULL; if (message) xenith_raise(message, "XEN300", "Database Error"); else xenith_db_statement_error(); }
static void xenith_db_step_error(int64_t raw) { xenith_db_error(raw && sqlite3_db_handle ? sqlite3_db_handle((sqlite3_stmt *)(intptr_t)raw) : NULL); }
int64_t xenith_db_prepare(int64_t handle,const unsigned char *sql,int64_t length) { if(!handle||!sqlite3_prepare_v2){xenith_db_statement_error();return 0;} sqlite3_stmt *stmt=NULL; int rc=sqlite3_prepare_v2((sqlite3 *)(intptr_t)handle,(const char *)sql,(int)length,&stmt,NULL); if(rc!=SQLITE_OK){xenith_db_error((sqlite3 *)(intptr_t)handle);return 0;} if(!stmt){xenith_raise("there is no SQL to prepare", "XEN300", "Database Error");return 0;} return (int64_t)(intptr_t)stmt; }
void xenith_db_bind_i64(int64_t raw,int32_t index,int64_t value) { if(!raw||!sqlite3_bind_int64||sqlite3_bind_int64((sqlite3_stmt *)(intptr_t)raw,index,value)!=SQLITE_OK)xenith_db_step_error(raw); }
void xenith_db_bind_float(int64_t raw,int32_t index,double value) { if(!raw||!sqlite3_bind_double||sqlite3_bind_double((sqlite3_stmt *)(intptr_t)raw,index,value)!=SQLITE_OK)xenith_db_step_error(raw); }
void xenith_db_bind_string(int64_t raw,int32_t index,const unsigned char *value,int64_t length) { if(!raw||!sqlite3_bind_text||length<0||length>INT32_MAX||sqlite3_bind_text((sqlite3_stmt *)(intptr_t)raw,index,(const char *)value,(int)length,SQLITE_TRANSIENT)!=SQLITE_OK)xenith_db_step_error(raw); }
void xenith_db_bind_bool(int64_t raw,int32_t index,int8_t value) { xenith_db_bind_i64(raw,index,value?1:0); }
void xenith_db_bind_null(int64_t raw,int32_t index) { if(!raw||!sqlite3_bind_null||sqlite3_bind_null((sqlite3_stmt *)(intptr_t)raw,index)!=SQLITE_OK)xenith_db_step_error(raw); }
int32_t xenith_db_step(int64_t raw) { if(!raw||!sqlite3_step){xenith_db_statement_error();return 0;} int rc=sqlite3_step((sqlite3_stmt *)(intptr_t)raw); if(rc==SQLITE_ROW)return 1; if(rc==SQLITE_DONE)return 0; xenith_db_step_error(raw);return 0; }
int64_t xenith_db_column_i64(int64_t raw,int32_t column) { if(!raw||!sqlite3_column_int64||column<0||column>=sqlite3_column_count((sqlite3_stmt *)(intptr_t)raw)){xenith_db_statement_error();return 0;}return sqlite3_column_int64((sqlite3_stmt *)(intptr_t)raw,column); }
double xenith_db_column_float(int64_t raw,int32_t column) { if(!raw||!sqlite3_column_double||column<0||column>=sqlite3_column_count((sqlite3_stmt *)(intptr_t)raw)){xenith_db_statement_error();return 0.0;}return sqlite3_column_double((sqlite3_stmt *)(intptr_t)raw,column); }
// What a column holds, as a text. The numbers are written as SQLite writes them, which takes
// it much longer.
static void xenith_db_text(sqlite3_stmt *statement, int column, int type, unsigned char **out, int64_t *length) {
    unsigned char number[32]; int64_t digits = 0;
    *out = xenith_empty_text; *length = 0;
    if (type == SQLITE_INTEGER && sqlite3_column_int64) xenith_format_i64(sqlite3_column_int64(statement, column), number, &digits);
    else if (type == SQLITE_FLOAT && sqlite3_column_double) xenith_format_short(sqlite3_column_double(statement, column), number, &digits);
    if (digits) { xenith_text(number, digits, out, length); return; }
    const unsigned char *text = sqlite3_column_text(statement, column);
    if (text) xenith_text(text, sqlite3_column_bytes(statement, column), out, length);
}
void xenith_db_column_string(int64_t raw, int32_t column, unsigned char **out, int64_t *length) {
    sqlite3_stmt *statement = (sqlite3_stmt *)(intptr_t)raw;
    *out = xenith_empty_text; *length = 0;
    if (!raw || !sqlite3_column_text || !sqlite3_column_bytes || !sqlite3_column_type || column < 0 || column >= sqlite3_column_count(statement)) { xenith_db_statement_error(); return; }
    xenith_db_text(statement, column, sqlite3_column_type(statement, column), out, length);
}
int8_t xenith_db_column_is_null(int64_t raw,int32_t column) { if(!raw||!sqlite3_column_type||column<0||column>=sqlite3_column_count((sqlite3_stmt *)(intptr_t)raw)){xenith_db_statement_error();return 0;}return sqlite3_column_type((sqlite3_stmt *)(intptr_t)raw,column)==SQLITE_NULL; }
int32_t xenith_db_column_count(int64_t raw) { if(!raw||!sqlite3_column_count){xenith_db_statement_error();return 0;}return sqlite3_column_count((sqlite3_stmt *)(intptr_t)raw); }
void xenith_db_reset(int64_t raw) { if(!raw||!sqlite3_reset||sqlite3_reset((sqlite3_stmt *)(intptr_t)raw)!=SQLITE_OK)xenith_db_statement_error(); }
// SQLite repeats here the error of the last step, which has been raised already.
void xenith_db_finalize(int64_t raw) { if(raw&&sqlite3_finalize)sqlite3_finalize((sqlite3_stmt *)(intptr_t)raw); }
// Generated functions that return a string, struct or more than two lanes
// take a StructReturn pointer. x86-64 passes it as the first argument, but on
// aarch64 Cranelift passes it in x8, the register AAPCS64 reserves for an
// indirect result. C only loads x8 when calling a function that returns a
// struct larger than 16 bytes by value, so on aarch64 every such callback is
// called as returning XenithIndirectResult and the real result is copied out
// of it. 128 bytes covers the largest result buffer the runtime hands out.
#if defined(__aarch64__)
typedef struct { unsigned char bytes[128]; } XenithIndirectResult;
#endif
// The functions of `check::host_functions`. Each lane of a result is 8 bytes. All of them are
// written, also when there is an error.
static void xenith_host_text(int64_t *out, const void *data, int64_t length) { unsigned char *text; xenith_text(data, length, &text, &out[1]); out[0] = (int64_t)(intptr_t)text; }
// A `list<Option<string>>` with every column. `Some` is the first variant of `Option`.
enum { XENITH_OPTION_SOME = 0, XENITH_OPTION_NONE = 1 };
typedef struct { int32_t tag; unsigned char *text; int64_t length; } XenithOptionalText;
static const XenithDescriptor xenith_optional_text_elements = {2, {{XENITH_STEP_GUARD, 0, XENITH_OPTION_SOME, 1}, {XENITH_STEP_TEXT, 8, 0, 0}}};
void xenith_host_db_row(int64_t raw, int64_t *out) {
    sqlite3_stmt *statement = (sqlite3_stmt *)(intptr_t)raw;
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    if (!raw || !sqlite3_column_text || !sqlite3_column_bytes || !sqlite3_column_type) { xenith_db_statement_error(); return; }
    int count = sqlite3_column_count(statement);
    XenithList *row = xenith_list_new(count, sizeof(XenithOptionalText));
    if (xenith_error_pending()) return;
    XenithOptionalText *cells = (XenithOptionalText *)row->data;
    for (int i = 0; i < count; i++) cells[i] = (XenithOptionalText){XENITH_OPTION_NONE, NULL, 0};
    xenith_set_descriptor(row, &xenith_optional_text_elements);
    out[0] = (int64_t)(intptr_t)row;
    for (int i = 0; i < count; i++) {
        int type = sqlite3_column_type(statement, i);
        if (type == SQLITE_NULL) continue;
        xenith_db_text(statement, i, type, &cells[i].text, &cells[i].length);
        cells[i].tag = XENITH_OPTION_SOME;
    }
}
void xenith_host_db_column_name(int64_t raw,int64_t column,int64_t *out) { xenith_host_text(out,NULL,0);if(!raw||!sqlite3_column_name||column<0||column>=sqlite3_column_count((sqlite3_stmt *)(intptr_t)raw)){xenith_db_statement_error();return;}const char *name=sqlite3_column_name((sqlite3_stmt *)(intptr_t)raw,(int)column);if(name)xenith_host_text(out,name,(int64_t)strlen(name)); }
"#,
    include_str!("tasks.c"),
    include_str!("crypto.c"),
    include_str!("compress.c"),
    include_str!("shared.c"),
    include_str!("values.c"),
    include_str!("regex.c"),
    r#"void xenith_tcp_timeout(int64_t connection, int64_t read_ms, int64_t write_ms, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; if (connection < 0 || read_ms < 0 || write_ms < 0) { xenith_fs_error("TCP timeouts must be non-negative", error, error_len); return; } struct timeval read_timeout = {read_ms / 1000, (read_ms % 1000) * 1000}; struct timeval write_timeout = {write_ms / 1000, (write_ms % 1000) * 1000}; if (setsockopt((int)connection, SOL_SOCKET, SO_RCVTIMEO, &read_timeout, sizeof(read_timeout)) < 0 || setsockopt((int)connection, SOL_SOCKET, SO_SNDTIMEO, &write_timeout, sizeof(write_timeout)) < 0) xenith_fs_error("unable to set TCP timeouts", error, error_len); xenith_socket_forget((int)connection); }
static void xenith_tcp_address_text(const struct sockaddr_in *endpoint, unsigned char **out, int64_t *out_len) { char host[INET_ADDRSTRLEN]; char buffer[INET_ADDRSTRLEN + 8]; if (!inet_ntop(AF_INET, &endpoint->sin_addr, host, sizeof(host))) { xenith_raise("unable to format TCP address", "XEN300", "TCP Error"); return; } int written = snprintf(buffer, sizeof(buffer), "%s:%d", host, (int)ntohs(endpoint->sin_port)); if (written <= 0 || written >= (int)sizeof(buffer)) { xenith_raise("unable to format TCP address", "XEN300", "TCP Error"); return; } xenith_text(buffer, written, out, out_len); }
static void xenith_tcp_storage_text(const struct sockaddr_storage *endpoint, unsigned char **out, int64_t *out_len) { char host[INET6_ADDRSTRLEN]; char buffer[INET6_ADDRSTRLEN + 16]; uint16_t port = 0; const void *address = NULL; if (endpoint->ss_family == AF_INET) { const struct sockaddr_in *ipv4 = (const struct sockaddr_in *)endpoint; address = &ipv4->sin_addr; port = ntohs(ipv4->sin_port); } else if (endpoint->ss_family == AF_INET6) { const struct sockaddr_in6 *ipv6 = (const struct sockaddr_in6 *)endpoint; address = &ipv6->sin6_addr; port = ntohs(ipv6->sin6_port); } else { xenith_raise("unable to format TCP address", "XEN300", "TCP Error"); return; } if (!inet_ntop(endpoint->ss_family, address, host, sizeof(host))) { xenith_raise("unable to format TCP address", "XEN300", "TCP Error"); return; } int written = endpoint->ss_family == AF_INET6 ? snprintf(buffer, sizeof(buffer), "[%s]:%u", host, (unsigned)port) : snprintf(buffer, sizeof(buffer), "%s:%u", host, (unsigned)port); if (written <= 0 || written >= (int)sizeof(buffer)) { xenith_raise("unable to format TCP address", "XEN300", "TCP Error"); return; } xenith_text(buffer, written, out, out_len); }
void xenith_tcp_local(int64_t connection, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; struct sockaddr_storage endpoint; socklen_t size = sizeof(endpoint); if (connection < 0 || getsockname((int)connection, (struct sockaddr *)&endpoint, &size) < 0) { xenith_raise("unable to read local TCP address", "XEN300", "TCP Error"); return; } xenith_tcp_storage_text(&endpoint, out, out_len); }
void xenith_tcp_peer(int64_t connection, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; struct sockaddr_storage endpoint; socklen_t size = sizeof(endpoint); if (connection < 0 || getpeername((int)connection, (struct sockaddr *)&endpoint, &size) < 0) { xenith_raise("unable to read peer TCP address", "XEN300", "TCP Error"); return; } xenith_tcp_storage_text(&endpoint, out, out_len); }
// A poller is the kernel's own set of the sockets a program waits on: kqueue
// here and epoll on Linux. A socket that is closed leaves it by itself.
#if defined(__linux__)
#include <sys/epoll.h>
int64_t xenith_tcp_poller(void) { int fd = epoll_create1(EPOLL_CLOEXEC); if (fd < 0) { xenith_raise("unable to create TCP poller", "XEN300", "TCP Error"); return -1; } return (int64_t)fd; }
void xenith_tcp_watch(int64_t poller, int64_t socket) { struct epoll_event event; memset(&event, 0, sizeof(event)); event.events = EPOLLIN | EPOLLRDHUP; event.data.fd = (int)socket; if (poller < 0 || socket < 0 || epoll_ctl((int)poller, EPOLL_CTL_ADD, (int)socket, &event) < 0) xenith_raise("unable to watch TCP socket", "XEN300", "TCP Error"); }
void xenith_tcp_unwatch(int64_t poller, int64_t socket) { struct epoll_event event; memset(&event, 0, sizeof(event)); if (poller < 0 || socket < 0 || epoll_ctl((int)poller, EPOLL_CTL_DEL, (int)socket, &event) < 0) xenith_raise("unable to stop watching TCP socket", "XEN300", "TCP Error"); }
void *xenith_tcp_ready(int64_t poller, int64_t maximum, int64_t timeout_ms) { if (poller < 0 || maximum <= 0 || maximum > 4096 || timeout_ms > 2147483647) { xenith_raise("TCP poller, maximum or timeout is invalid", "XEN300", "TCP Error"); return xenith_list_new(0, 8); } struct epoll_event *events = malloc((size_t)maximum * sizeof(struct epoll_event)); if (!events) { xenith_allocation_failure(); return xenith_list_new(0, 8); } if (xenith_task_count && xenith_wait_socket((int)poller, 0, timeout_ms) >= 0) timeout_ms = 0; int count; do { count = epoll_wait((int)poller, events, (int)maximum, timeout_ms < 0 ? -1 : (int)timeout_ms); } while (count < 0 && errno == EINTR); if (count < 0) { free(events); xenith_raise("unable to wait on TCP poller", "XEN300", "TCP Error"); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(count, 8); if (!xenith_error_pending()) for (int i = 0; i < count; i++) { int64_t socket = (int64_t)events[i].data.fd; memcpy(list->data + (size_t)i * 8, &socket, 8); } free(events); return list; }
#else
#include <sys/event.h>
int64_t xenith_tcp_poller(void) { int fd = kqueue(); if (fd < 0) { xenith_raise("unable to create TCP poller", "XEN300", "TCP Error"); return -1; } return (int64_t)fd; }
void xenith_tcp_watch(int64_t poller, int64_t socket) { struct kevent change; EV_SET(&change, (uintptr_t)socket, EVFILT_READ, EV_ADD, 0, 0, NULL); if (poller < 0 || socket < 0 || kevent((int)poller, &change, 1, NULL, 0, NULL) < 0) xenith_raise("unable to watch TCP socket", "XEN300", "TCP Error"); }
void xenith_tcp_unwatch(int64_t poller, int64_t socket) { struct kevent change; EV_SET(&change, (uintptr_t)socket, EVFILT_READ, EV_DELETE, 0, 0, NULL); if (poller < 0 || socket < 0 || kevent((int)poller, &change, 1, NULL, 0, NULL) < 0) xenith_raise("unable to stop watching TCP socket", "XEN300", "TCP Error"); }
void *xenith_tcp_ready(int64_t poller, int64_t maximum, int64_t timeout_ms) { if (poller < 0 || maximum <= 0 || maximum > 4096) { xenith_raise("TCP poller, maximum or timeout is invalid", "XEN300", "TCP Error"); return xenith_list_new(0, 8); } struct kevent *events = malloc((size_t)maximum * sizeof(struct kevent)); if (!events) { xenith_allocation_failure(); return xenith_list_new(0, 8); } if (xenith_task_count && xenith_wait_socket((int)poller, 0, timeout_ms) >= 0) timeout_ms = 0; struct timespec wait = {timeout_ms / 1000, (timeout_ms % 1000) * 1000000}; int count; do { count = kevent((int)poller, NULL, 0, events, (int)maximum, timeout_ms < 0 ? NULL : &wait); } while (count < 0 && errno == EINTR); if (count < 0) { free(events); xenith_raise("unable to wait on TCP poller", "XEN300", "TCP Error"); return xenith_list_new(0, 8); } XenithList *list = xenith_list_new(count, 8); if (!xenith_error_pending()) for (int i = 0; i < count; i++) { int64_t socket = (int64_t)events[i].ident; memcpy(list->data + (size_t)i * 8, &socket, 8); } free(events); return list; }
#endif
static void xenith_json_ws(const unsigned char *text, int64_t length, int64_t *cursor) { while (*cursor < length && (text[*cursor] == ' ' || text[*cursor] == '\t' || text[*cursor] == '\r' || text[*cursor] == '\n')) (*cursor)++; }
// Where the first `"`, backslash or control character is from `at` on, or `length`. It looks
// at eight bytes at once: in each byte of `found`, the highest bit tells if it is one. Only
// bytes after a real one can be wrong.
static int64_t xenith_json_plain_until(const unsigned char *text, int64_t length, int64_t at) {
    const uint64_t ones = 0x0101010101010101, high = 0x8080808080808080;
    for (uint64_t word; length - at >= 8; at += 8) {
        memcpy(&word, text + at, 8);
        uint64_t quote = word ^ ones * '"', slash = word ^ ones * '\\';
        uint64_t found = (((quote - ones) & ~quote) | ((slash - ones) & ~slash) | ((word - ones * 0x20) & ~word)) & high;
        if (found) break;
    }
    while (at < length && text[at] >= 0x20 && text[at] != '"' && text[at] != '\\') at++;
    return at;
}
static int xenith_json_string_token(const unsigned char *text, int64_t length, int64_t *cursor) {
    if (*cursor >= length || text[(*cursor)++] != '"') return 0;
    while ((*cursor = xenith_json_plain_until(text, length, *cursor)) < length) {
        unsigned char c = text[(*cursor)++];
        if (c == '"') return 1;
        if (c != '\\') return 0;
        if (*cursor >= length) return 0;
        c = text[(*cursor)++];
        if (c == 'u') {
            for (int i = 0; i < 4; i++) {
                if (*cursor >= length || !((text[*cursor] >= '0' && text[*cursor] <= '9') || (text[*cursor] >= 'a' && text[*cursor] <= 'f') || (text[*cursor] >= 'A' && text[*cursor] <= 'F'))) return 0;
                (*cursor)++;
            }
        } else if (!(c == '"' || c == '\\' || c == '/' || c == 'b' || c == 'f' || c == 'n' || c == 'r' || c == 't')) return 0;
    }
    return 0;
}
typedef struct { unsigned char kind; unsigned char state; } XenithJsonFrame;
static int xenith_json_value(const unsigned char *text, int64_t length, int64_t *cursor, int depth) {
    (void)depth;
    XenithJsonFrame local[64];
    XenithJsonFrame *stack = local;
    size_t stack_capacity = 64;
    size_t stack_length = 0;
    int heap_stack = 0;
    int need_value = 1;
    int complete = 0;
    for (;;) {
        if (need_value) {
            xenith_json_ws(text, length, cursor);
            if (*cursor >= length) goto invalid;
            unsigned char c = text[*cursor];
            if (c == '{' || c == '[') {
                (*cursor)++;
                if (stack_length == stack_capacity) {
                    size_t next_capacity = stack_capacity * 2;
                    XenithJsonFrame *grown = malloc(next_capacity * sizeof(*stack));
                    if (!grown) { if (heap_stack) free(stack); xenith_allocation_failure(); return 0; }
                    memcpy(grown, stack, stack_length * sizeof(*stack));
                    if (heap_stack) free(stack);
                    stack = grown; stack_capacity = next_capacity; heap_stack = 1;
                }
                stack[stack_length++] = (XenithJsonFrame){c, 0};
                need_value = 0;
                continue;
            }
            if (c == '"') {
                if (!xenith_json_string_token(text, length, cursor)) goto invalid;
            } else if ((c == 't' && *cursor + 4 <= length && !memcmp(text + *cursor, "true", 4)) || (c == 'f' && *cursor + 5 <= length && !memcmp(text + *cursor, "false", 5)) || (c == 'n' && *cursor + 4 <= length && !memcmp(text + *cursor, "null", 4))) {
                *cursor += c == 'f' ? 5 : 4;
            } else if (c == '-' || (c >= '0' && c <= '9')) {
                int64_t start = *cursor;
                if (text[*cursor] == '-') (*cursor)++;
                if (*cursor >= length) goto invalid;
                if (text[*cursor] == '0') (*cursor)++;
                else {
                    if (text[*cursor] < '1' || text[*cursor] > '9') goto invalid;
                    while (*cursor < length && text[*cursor] >= '0' && text[*cursor] <= '9') (*cursor)++;
                }
                if (*cursor < length && text[*cursor] == '.') {
                    (*cursor)++;
                    if (*cursor >= length || text[*cursor] < '0' || text[*cursor] > '9') goto invalid;
                    while (*cursor < length && text[*cursor] >= '0' && text[*cursor] <= '9') (*cursor)++;
                }
                if (*cursor < length && (text[*cursor] == 'e' || text[*cursor] == 'E')) {
                    (*cursor)++;
                    if (*cursor < length && (text[*cursor] == '+' || text[*cursor] == '-')) (*cursor)++;
                    if (*cursor >= length || text[*cursor] < '0' || text[*cursor] > '9') goto invalid;
                    while (*cursor < length && text[*cursor] >= '0' && text[*cursor] <= '9') (*cursor)++;
                }
                if (*cursor <= start) goto invalid;
            } else goto invalid;
            complete = 1;
            need_value = 0;
        }
        if (complete) {
            if (!stack_length) { if (heap_stack) free(stack); return 1; }
            XenithJsonFrame *parent = &stack[stack_length - 1];
            parent->state = parent->kind == '[' ? 2 : 5;
            complete = 0;
        }
        xenith_json_ws(text, length, cursor);
        if (!stack_length) goto invalid;
        XenithJsonFrame *frame = &stack[stack_length - 1];
        if (frame->kind == '[') {
            if (frame->state == 0) {
                if (*cursor < length && text[*cursor] == ']') { (*cursor)++; stack_length--; complete = 1; continue; }
                frame->state = 1; need_value = 1; continue;
            }
            if (frame->state == 1) goto invalid;
            if (*cursor < length && text[*cursor] == ',') { (*cursor)++; frame->state = 1; need_value = 1; continue; }
            if (*cursor < length && text[*cursor] == ']') { (*cursor)++; stack_length--; complete = 1; continue; }
            goto invalid;
        }
        if (frame->state == 0 || frame->state == 4) {
            if (frame->state == 0 && *cursor < length && text[*cursor] == '}') { (*cursor)++; stack_length--; complete = 1; continue; }
            frame->state = 1;
            if (!xenith_json_string_token(text, length, cursor)) goto invalid;
            frame->state = 2;
            continue;
        }
        if (frame->state == 2) {
            xenith_json_ws(text, length, cursor);
            if (*cursor >= length || text[(*cursor)++] != ':') goto invalid;
            frame->state = 3; need_value = 1; continue;
        }
        if (frame->state == 3) { frame->state = 5; need_value = 1; continue; }
        if (frame->state != 5) goto invalid;
        if (*cursor < length && text[*cursor] == ',') { (*cursor)++; frame->state = 4; continue; }
        if (*cursor < length && text[*cursor] == '}') { (*cursor)++; stack_length--; complete = 1; continue; }
        goto invalid;
    }
invalid:
    if (heap_stack) free(stack);
    return 0;
}
static int xenith_json_is_valid(const unsigned char *text, int64_t length) { int64_t cursor = 0; if (!xenith_json_value(text, length, &cursor, 0)) return 0; xenith_json_ws(text, length, &cursor); return cursor == length; }
/* Prints JSON that is known to be valid with a line for each part. */
static void xenith_json_print(FILE *file, const unsigned char *text, int64_t length) {
    int depth = 0;
    for (int64_t i = 0; i < length; i++) {
        unsigned char c = text[i];
        if (c == '"') {
            int64_t start = i;
            xenith_json_string_token(text, length, &i);
            fwrite(text + start, 1, (size_t)(i - start), file);
            i--;
            continue;
        }
        if (c == ' ' || c == '\t' || c == '\r' || c == '\n') continue;
        int opens = c == '{' || c == '[';
        int closes = c == '}' || c == ']';
        if (opens) {
            int64_t next = i + 1;
            xenith_json_ws(text, length, &next);
            if (text[next] == '}' || text[next] == ']') {
                fputc(c, file);
                fputc(text[next], file);
                i = next;
                continue;
            }
            depth++;
        }
        if (closes) depth--;
        if (!closes) fputc(c, file);
        if (c == ':') fputc(' ', file);
        if (opens || closes || c == ',') {
            fputc('\n', file);
            for (int level = 0; level < depth && level < 100; level++) fputs("  ", file);
        }
        if (closes) fputc(c, file);
    }
}
/* Whether JSON that starts at `at` is worth more than one line: an object that isn't empty, or a list of objects. */
static int xenith_json_has_parts(const unsigned char *text, int64_t length, int64_t at) {
    int object = text[at] == '{';
    at++;
    xenith_json_ws(text, length, &at);
    return at < length && text[at] == (object ? '"' : '{');
}
static int xenith_is_terminal(FILE *file) {
    static int known[2] = { -1, -1 };
    int *answer = &known[file == stderr];
    if (*answer < 0) *answer = isatty(fileno(file));
    return *answer;
}
/* Writes a text to stdout or stderr. People read what a terminal shows, so JSON in it gets lines there. Files and other programs get the text as it is. */
static void xenith_print(FILE *file, const unsigned char *text, int64_t length) {
    int64_t written = 0;
    if (length > 0 && xenith_is_terminal(file)) {
        flockfile(file);
        /* Each bracket that starts no JSON costs a look at the text after it, so there is an end to that. */
        int tries = 64;
        for (int64_t at = 0; at < length && tries; at++) {
            if ((text[at] != '{' && text[at] != '[') || !xenith_json_has_parts(text, length, at)) continue;
            int64_t end = at;
            if (!xenith_json_value(text, length, &end, 0)) { tries--; continue; }
            fwrite(text + written, 1, (size_t)(at - written), file);
            xenith_json_print(file, text + at, end - at);
            written = end;
            at = end - 1;
        }
        funlockfile(file);
    }
    fwrite(text + written, 1, (size_t)(length - written), file);
}
static int xenith_json_append_n(char **out, int64_t *length, int64_t *capacity, const unsigned char *text, int64_t add) { if (add < 0 || *length > INT64_MAX - add - 1) { xenith_allocation_failure(); return 0; } while (*length + add + 1 > *capacity) { if (*capacity > INT64_MAX / 2) { xenith_allocation_failure(); return 0; } int64_t next = *capacity * 2; char *grown = xenith_text_grow(*out, next); if (!grown) { xenith_allocation_failure(); return 0; } *out = grown; *capacity = next; } if (add) memcpy(*out + *length, text, (size_t)add); *length += add; (*out)[*length] = 0; return 1; }
static int xenith_json_indent(char **out, int64_t *length, int64_t *capacity, int depth) { for (int i = 0; i < depth; i++) if (!xenith_json_append_n(out, length, capacity, (const unsigned char *)"  ", 2)) return 0; return 1; }
static int xenith_json_format_value(const unsigned char *text, int64_t text_len, int64_t *cursor, int depth, char **out, int64_t *out_len, int64_t *capacity) { xenith_json_ws(text, text_len, cursor); if (*cursor >= text_len) return 0; int64_t start = *cursor; unsigned char opener = text[*cursor]; if (opener != '{' && opener != '[') { if (!xenith_json_value(text, text_len, cursor, depth)) return 0; return xenith_json_append_n(out, out_len, capacity, text + start, *cursor - start); } unsigned char closer = opener == '{' ? '}' : ']'; (*cursor)++; xenith_json_ws(text, text_len, cursor); if (*cursor < text_len && text[*cursor] == closer) { (*cursor)++; return xenith_json_append_n(out, out_len, capacity, text + start, 1) && xenith_json_append_n(out, out_len, capacity, text + *cursor - 1, 1); } if (!xenith_json_append_n(out, out_len, capacity, text + start, 1) || !xenith_json_append_n(out, out_len, capacity, (const unsigned char *)"\n", 1)) return 0; for (;;) { if (!xenith_json_indent(out, out_len, capacity, depth + 1)) return 0; if (opener == '{') { if (!xenith_json_format_value(text, text_len, cursor, depth + 1, out, out_len, capacity)) return 0; xenith_json_ws(text, text_len, cursor); if (*cursor >= text_len || text[(*cursor)++] != ':') return 0; if (!xenith_json_append_n(out, out_len, capacity, (const unsigned char *)": ", 2)) return 0; } if (!xenith_json_format_value(text, text_len, cursor, depth + 1, out, out_len, capacity)) return 0; xenith_json_ws(text, text_len, cursor); if (*cursor >= text_len) return 0; unsigned char delimiter = text[(*cursor)++]; if (delimiter == closer) { if (!xenith_json_append_n(out, out_len, capacity, (const unsigned char *)"\n", 1) || !xenith_json_indent(out, out_len, capacity, depth)) return 0; return xenith_json_append_n(out, out_len, capacity, &closer, 1); } if (delimiter != ',' || !xenith_json_append_n(out, out_len, capacity, (const unsigned char *)",\n", 2)) return 0; } }
void xenith_json_format(const unsigned char *body, int64_t body_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = xenith_empty_text; *out_len = 0; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); return; } int64_t capacity = 256, length = 0, cursor = 0; char *result = (char *)xenith_text_alloc(capacity); if (!result) { xenith_allocation_failure(); return; } result[0] = 0; if (!xenith_json_format_value(body, body_len, &cursor, 0, &result, &length, &capacity) || xenith_error_pending()) { xenith_release(result); return; } xenith_json_ws(body, body_len, &cursor); if (cursor != body_len) { xenith_release(result); xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); return; } *out = (unsigned char *)result; *out_len = length; }
static int xenith_json_hex(unsigned char c) { if (c >= '0' && c <= '9') return c - '0'; if (c >= 'a' && c <= 'f') return c - 'a' + 10; if (c >= 'A' && c <= 'F') return c - 'A' + 10; return -1; }
static int xenith_json_key_matches(const unsigned char *text, int64_t start, int64_t end, const unsigned char *key, int64_t key_len) { int64_t i = start + 1, k = 0; while (i < end - 1) { unsigned char c = text[i++]; if (c == '\\') { c = text[i++]; if (c == 'u') { int cp = 0; for (int n = 0; n < 4; n++) { int digit = xenith_json_hex(text[i++]); if (digit < 0) return 0; cp = (cp << 4) | digit; } if (cp >= 0xd800 && cp <= 0xdbff && i + 5 < end && text[i] == '\\' && text[i + 1] == 'u') { i += 2; int low = 0; for (int n = 0; n < 4; n++) { int digit = xenith_json_hex(text[i++]); if (digit < 0) return 0; low = (low << 4) | digit; } if (low < 0xdc00 || low > 0xdfff) return 0; cp = 0x10000 + ((cp - 0xd800) << 10) + (low - 0xdc00); } unsigned char encoded[4]; int size; if (cp < 0x80) { encoded[0] = cp; size = 1; } else if (cp < 0x800) { encoded[0] = 0xc0 | (cp >> 6); encoded[1] = 0x80 | (cp & 0x3f); size = 2; } else if (cp < 0x10000) { encoded[0] = 0xe0 | (cp >> 12); encoded[1] = 0x80 | ((cp >> 6) & 0x3f); encoded[2] = 0x80 | (cp & 0x3f); size = 3; } else { encoded[0] = 0xf0 | (cp >> 18); encoded[1] = 0x80 | ((cp >> 12) & 0x3f); encoded[2] = 0x80 | ((cp >> 6) & 0x3f); encoded[3] = 0x80 | (cp & 0x3f); size = 4; } if (k + size > key_len || memcmp(key + k, encoded, (size_t)size)) return 0; k += size; continue; } if (c == 'b') c = '\b'; else if (c == 'f') c = '\f'; else if (c == 'n') c = '\n'; else if (c == 'r') c = '\r'; else if (c == 't') c = '\t'; } if (k >= key_len || key[k++] != c) return 0; } return k == key_len; }
static void xenith_json_copy_span(const unsigned char *text, int64_t start, int64_t end, unsigned char **out, int64_t *out_len) { xenith_text(text + start, end - start, out, out_len); }
void xenith_json_kind(const unsigned char *body, int64_t body_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = xenith_empty_text; *out_len = 0; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); const char *kind = body[cursor] == '{' ? "object" : body[cursor] == '[' ? "array" : body[cursor] == '"' ? "string" : body[cursor] == 't' || body[cursor] == 'f' ? "boolean" : body[cursor] == 'n' ? "null" : "number"; xenith_text(kind, (int64_t)strlen(kind), out, out_len); }
void xenith_json_get(const unsigned char *body, int64_t body_len, const unsigned char *key, int64_t key_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = xenith_empty_text; *out_len = 0; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '{') { xenith_fs_error("JSON value is not an object", error, error_len); return; } xenith_json_ws(body, body_len, &cursor); while (cursor < body_len && body[cursor] != '}') { int64_t key_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t key_end = cursor; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); int64_t value_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; if (xenith_json_key_matches(body, key_start, key_end, key, key_len)) { xenith_json_copy_span(body, value_start, cursor, out, out_len); return; } xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } xenith_fs_error("JSON object key was not found", error, error_len); }
void xenith_json_at(const unsigned char *body, int64_t body_len, int64_t index, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = xenith_empty_text; *out_len = 0; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '[') { xenith_fs_error("JSON value is not an array", error, error_len); return; } if (index < 0) { xenith_fs_error("JSON array index is out of bounds", error, error_len); return; } xenith_json_ws(body, body_len, &cursor); for (int64_t current = 0; cursor < body_len && body[cursor] != ']'; current++) { int64_t start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; if (current == index) { xenith_json_copy_span(body, start, cursor, out, out_len); return; } xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } xenith_fs_error("JSON array index is out of bounds", error, error_len); }
void xenith_json_validate(const unsigned char *body, int64_t body_len, unsigned char **error, int64_t *error_len) { *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) xenith_fs_error("invalid JSON: expected a complete JSON value", error, error_len); }
void xenith_json_object(const unsigned char *body, int64_t body_len, void **map_out, unsigned char **error, int64_t *error_len) { *map_out = &xenith_error_map; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_fs_error("invalid JSON object: expected a complete JSON value", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '{') { xenith_fs_error("invalid JSON object: expected `{`", error, error_len); return; } xenith_json_ws(body, body_len, &cursor); int64_t count = 0; if (cursor < body_len && body[cursor] != '}') { for (;;) { if (cursor >= body_len || body[cursor] != '"' || !xenith_json_value(body, body_len, &cursor, 0)) { xenith_fs_error("invalid JSON object key", error, error_len); return; } xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != ':') { xenith_fs_error("invalid JSON object: expected `:`", error, error_len); return; } if (!xenith_json_value(body, body_len, &cursor, 0)) { xenith_fs_error("invalid JSON object value", error, error_len); return; } count++; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len) { xenith_fs_error("invalid JSON object: missing `}`", error, error_len); return; } unsigned char delimiter = body[cursor++]; if (delimiter == '}') break; if (delimiter != ',') { xenith_fs_error("invalid JSON object: expected `,`", error, error_len); return; } xenith_json_ws(body, body_len, &cursor); } } XenithMap *map = xenith_map_new(count, 16); if (xenith_error_pending()) { *map_out = map; return; } xenith_set_descriptor(map, &xenith_text_elements); cursor = 0; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); for (int64_t slot = 0; slot < count; slot++) { int64_t key_start = cursor + 1; if (!xenith_json_value(body, body_len, &cursor, 0)) { xenith_fs_error("invalid JSON object key", error, error_len); return; } int64_t key_len = cursor - key_start - 1; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); int64_t value_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) { xenith_fs_error("invalid JSON object value", error, error_len); return; } int64_t value_len = cursor - value_start; unsigned char pair[16]; xenith_put_text(pair, body + value_start, value_len); xenith_map_put(map, slot, body + key_start, key_len, pair); if (xenith_error_pending()) return; xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } } *map_out = map; }
void xenith_json_string(const unsigned char *value, int64_t value_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) {
    *out = xenith_empty_text; *out_len = 0; *error = xenith_empty_text; *error_len = 0;
    int64_t cursor = 0; xenith_json_ws(value, value_len, &cursor);
    if (cursor >= value_len || value[cursor++] != '"') { xenith_fs_error("JSON value is not a string", error, error_len); return; }
    int64_t capacity = value_len > 0 ? value_len : 1;
    unsigned char *result = xenith_text_alloc(capacity);
    if (!result) { xenith_allocation_failure(); return; }
    int64_t length = 0;
    while (cursor < value_len) {
        unsigned char c = value[cursor++];
        if (c == '"') {
            xenith_json_ws(value, value_len, &cursor);
            if (cursor != value_len) { xenith_release(result); xenith_fs_error("JSON string has trailing data", error, error_len); return; }
            *out = length ? result : xenith_empty_text; *out_len = length;
            if (!length) xenith_release(result);
            return;
        }
        if (c == '\\') {
            if (cursor >= value_len) break;
            c = value[cursor++];
            if (c == '"' || c == '\\' || c == '/') result[length++] = c;
            else if (c == 'b') result[length++] = '\b';
            else if (c == 'f') result[length++] = '\f';
            else if (c == 'n') result[length++] = '\n';
            else if (c == 'r') result[length++] = '\r';
            else if (c == 't') result[length++] = '\t';
            else if (c == 'u') {
                int codepoint = 0;
                for (int n = 0; n < 4; n++) { if (cursor >= value_len) { xenith_release(result); xenith_fs_error("JSON string has an incomplete Unicode escape", error, error_len); return; } int digit = xenith_json_hex(value[cursor++]); if (digit < 0) { xenith_release(result); xenith_fs_error("JSON string has an invalid Unicode escape", error, error_len); return; } codepoint = (codepoint << 4) | digit; }
                if (codepoint >= 0xd800 && codepoint <= 0xdbff) {
                    if (cursor + 6 > value_len || value[cursor] != '\\' || value[cursor + 1] != 'u') { xenith_release(result); xenith_fs_error("JSON string has an unmatched Unicode surrogate", error, error_len); return; }
                    cursor += 2; int low = 0;
                    for (int n = 0; n < 4; n++) { int digit = xenith_json_hex(value[cursor++]); if (digit < 0) { xenith_release(result); xenith_fs_error("JSON string has an invalid Unicode escape", error, error_len); return; } low = (low << 4) | digit; }
                    if (low < 0xdc00 || low > 0xdfff) { xenith_release(result); xenith_fs_error("JSON string has an unmatched Unicode surrogate", error, error_len); return; }
                    codepoint = 0x10000 + ((codepoint - 0xd800) << 10) + (low - 0xdc00);
                } else if (codepoint >= 0xdc00 && codepoint <= 0xdfff) { xenith_release(result); xenith_fs_error("JSON string has an unmatched Unicode surrogate", error, error_len); return; }
                if (codepoint < 0x80) result[length++] = (unsigned char)codepoint;
                else if (codepoint < 0x800) { result[length++] = 0xc0 | (codepoint >> 6); result[length++] = 0x80 | (codepoint & 0x3f); }
                else if (codepoint < 0x10000) { result[length++] = 0xe0 | (codepoint >> 12); result[length++] = 0x80 | ((codepoint >> 6) & 0x3f); result[length++] = 0x80 | (codepoint & 0x3f); }
                else { result[length++] = 0xf0 | (codepoint >> 18); result[length++] = 0x80 | ((codepoint >> 12) & 0x3f); result[length++] = 0x80 | ((codepoint >> 6) & 0x3f); result[length++] = 0x80 | (codepoint & 0x3f); }
            } else { xenith_release(result); xenith_fs_error("JSON string contains an unsupported escape", error, error_len); return; }
        } else if (c < 0x20) { xenith_release(result); xenith_fs_error("JSON string contains a control character", error, error_len); return; }
        else result[length++] = c;
    }
    xenith_release(result); xenith_fs_error("JSON string is not terminated", error, error_len);
}
void xenith_json_i64(const unsigned char *value, int64_t value_len, int64_t *out, unsigned char **error, int64_t *error_len) {
    *out = 0; *error = xenith_empty_text; *error_len = 0;
    if (!xenith_json_is_valid(value, value_len)) { xenith_fs_error("JSON value is not an i64", error, error_len); return; }
    int64_t start = 0; xenith_json_ws(value, value_len, &start);
    int64_t end = start;
    if (end < value_len && value[end] == '-') end++;
    if (end >= value_len || value[end] < '0' || value[end] > '9') { xenith_fs_error("JSON value is not an i64", error, error_len); return; }
    while (end < value_len && value[end] >= '0' && value[end] <= '9') end++;
    if (end < value_len && (value[end] == '.' || value[end] == 'e' || value[end] == 'E')) { xenith_fs_error("JSON value is not an i64", error, error_len); return; }
    char buffer[64]; int64_t token_len = end - start;
    if (token_len <= 0 || token_len >= (int64_t)sizeof(buffer)) { xenith_fs_error("JSON value is not an i64", error, error_len); return; }
    memcpy(buffer, value + start, (size_t)token_len); buffer[token_len] = 0;
    char *parsed_end = NULL; errno = 0; long long parsed = strtoll(buffer, &parsed_end, 10);
    if (errno || parsed_end == buffer || *parsed_end) { xenith_fs_error("JSON value is not an i64", error, error_len); return; }
    *out = (int64_t)parsed;
}
void xenith_json_bool(const unsigned char *value, int64_t value_len, int8_t *out, unsigned char **error, int64_t *error_len) {
    *out = 0; *error = xenith_empty_text; *error_len = 0;
    if (!xenith_json_is_valid(value, value_len)) { xenith_fs_error("JSON value is not a bool", error, error_len); return; }
    int64_t cursor = 0; xenith_json_ws(value, value_len, &cursor);
    if (cursor + 4 <= value_len && !memcmp(value + cursor, "true", 4)) { cursor += 4; *out = 1; }
    else if (cursor + 5 <= value_len && !memcmp(value + cursor, "false", 5)) cursor += 5;
    else { xenith_fs_error("JSON value is not a bool", error, error_len); return; }
    xenith_json_ws(value, value_len, &cursor);
    if (cursor != value_len) { *out = 0; xenith_fs_error("JSON value is not a bool", error, error_len); }
}
void xenith_json_escape(const unsigned char *value, int64_t value_len, unsigned char **out, int64_t *out_len) { *out = xenith_empty_text; *out_len = 0; if (value_len < 0 || value_len > (INT64_MAX - 3) / 6) { xenith_allocation_failure(); return; }
    // Most texts have nothing to escape.
    if (xenith_json_plain_until(value, value_len, 0) == value_len) {
        unsigned char *quoted = xenith_text_alloc(value_len + 2);
        if (!quoted) return;
        quoted[0] = '"'; memcpy(quoted + 1, value, (size_t)value_len); quoted[value_len + 1] = '"';
        *out = quoted; *out_len = value_len + 2;
        return;
    }
    int64_t capacity = value_len * 6 + 3; unsigned char *result = xenith_text_alloc(capacity); if (!result) { xenith_allocation_failure(); return; } int64_t cursor = 0; result[cursor++] = '"'; for (int64_t i = 0; i < value_len; i++) { unsigned char c = value[i]; if (c == '"' || c == '\\') { result[cursor++] = '\\'; result[cursor++] = c; } else if (c == '\b' || c == '\f' || c == '\n' || c == '\r' || c == '\t') { result[cursor++] = '\\'; result[cursor++] = c == '\b' ? 'b' : c == '\f' ? 'f' : c == '\n' ? 'n' : c == '\r' ? 'r' : 't'; } else if (c < 0x20) { snprintf((char *)result + cursor, 7, "\\u%04x", c); cursor += 6; } else result[cursor++] = c; } result[cursor++] = '"'; result[cursor] = 0; *out = result; *out_len = cursor; }
static void xenith_json_result_error(const char *message, unsigned char **error, int64_t *error_len) { xenith_fs_error(message, error, error_len); }
static void xenith_json_result_text(const char *text, unsigned char **out, int64_t *out_len) { xenith_fs_error(text, out, out_len); }
void xenith_json_object_new(unsigned char **out, int64_t *out_len) { xenith_json_result_text("{}", out, out_len); }
void xenith_json_array_new(unsigned char **out, int64_t *out_len) { xenith_json_result_text("[]", out, out_len); }
void xenith_json_object_set(const unsigned char *body, int64_t body_len, const unsigned char *key, int64_t key_len, const unsigned char *replacement, int64_t replacement_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = *error = xenith_empty_text; *out_len = *error_len = 0; if (!xenith_json_is_valid(body, body_len) || !xenith_json_is_valid(replacement, replacement_len)) { xenith_json_result_error("object and replacement must be valid JSON", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '{') { xenith_json_result_error("JSON value is not an object", error, error_len); return; } unsigned char *escaped_key = NULL; int64_t escaped_key_len = 0; xenith_json_escape(key, key_len, &escaped_key, &escaped_key_len); if (xenith_error_pending()) return; int64_t capacity = body_len + replacement_len + escaped_key_len + 16, length = 0; if (capacity < 16) capacity = 16; char *result = (char *)xenith_text_alloc(capacity); if (!result) { xenith_release(escaped_key); xenith_allocation_failure(); return; } result[0] = 0; xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"{", 1); xenith_json_ws(body, body_len, &cursor); int count = 0, found = 0; while (cursor < body_len && body[cursor] != '}') { int64_t key_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t key_end = cursor; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); int64_t value_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t value_end = cursor; if (count++) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); xenith_json_append_n(&result, &length, &capacity, body + key_start, key_end - key_start); xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)":", 1); if (xenith_json_key_matches(body, key_start, key_end, key, key_len)) { xenith_json_append_n(&result, &length, &capacity, replacement, replacement_len); found = 1; } else xenith_json_append_n(&result, &length, &capacity, body + value_start, value_end - value_start); xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } if (!found) { if (count) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); xenith_json_append_n(&result, &length, &capacity, escaped_key, escaped_key_len); xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)":", 1); xenith_json_append_n(&result, &length, &capacity, replacement, replacement_len); } xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"}", 1); xenith_release(escaped_key); if (xenith_error_pending()) { xenith_release(result); return; } *out = (unsigned char *)result; *out_len = length; }
void xenith_json_object_remove(const unsigned char *body, int64_t body_len, const unsigned char *key, int64_t key_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = *error = xenith_empty_text; *out_len = *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_json_result_error("value must be valid JSON", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '{') { xenith_json_result_error("JSON value is not an object", error, error_len); return; } int64_t capacity = body_len + 16, length = 0; char *result = (char *)xenith_text_alloc(capacity); if (!result) { xenith_allocation_failure(); return; } result[0] = 0; xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"{", 1); xenith_json_ws(body, body_len, &cursor); int count = 0, found = 0; while (cursor < body_len && body[cursor] != '}') { int64_t key_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t key_end = cursor; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); int64_t value_start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t value_end = cursor; if (xenith_json_key_matches(body, key_start, key_end, key, key_len)) found = 1; else { if (count++) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); xenith_json_append_n(&result, &length, &capacity, body + key_start, key_end - key_start); xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)":", 1); xenith_json_append_n(&result, &length, &capacity, body + value_start, value_end - value_start); } xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"}", 1); if (xenith_error_pending()) { xenith_release(result); return; } if (!found) { xenith_release(result); xenith_json_result_error("JSON object key was not found", error, error_len); return; } *out = (unsigned char *)result; *out_len = length; }
static void xenith_json_array_edit(const unsigned char *body, int64_t body_len, int64_t index, const unsigned char *replacement, int64_t replacement_len, int append_value, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = *error = xenith_empty_text; *out_len = *error_len = 0; if (!xenith_json_is_valid(body, body_len) || !xenith_json_is_valid(replacement, replacement_len)) { xenith_json_result_error("array and replacement must be valid JSON", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '[') { xenith_json_result_error("JSON value is not an array", error, error_len); return; } if (!append_value && index < 0) { xenith_json_result_error("JSON array index is out of bounds", error, error_len); return; } int64_t capacity = body_len + replacement_len + 16, length = 0; char *result = (char *)xenith_text_alloc(capacity); if (!result) { xenith_allocation_failure(); return; } result[0] = 0; xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"[", 1); xenith_json_ws(body, body_len, &cursor); int64_t current = 0; while (cursor < body_len && body[cursor] != ']') { int64_t start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t end = cursor; if (current == index && !append_value) { xenith_json_append_n(&result, &length, &capacity, replacement, replacement_len); } else xenith_json_append_n(&result, &length, &capacity, body + start, end - start); current++; xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; if (cursor < body_len && body[cursor] != ']') xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); } if (!append_value && index >= current) { xenith_release(result); xenith_json_result_error("JSON array index is out of bounds", error, error_len); return; } if (append_value) { if (current) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); xenith_json_append_n(&result, &length, &capacity, replacement, replacement_len); } xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"]", 1); if (xenith_error_pending()) { xenith_release(result); return; } *out = (unsigned char *)result; *out_len = length; }
void xenith_json_array_append(const unsigned char *body, int64_t body_len, const unsigned char *replacement, int64_t replacement_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { xenith_json_array_edit(body, body_len, -1, replacement, replacement_len, 1, out, out_len, error, error_len); }
void xenith_json_array_set(const unsigned char *body, int64_t body_len, int64_t index, const unsigned char *replacement, int64_t replacement_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { xenith_json_array_edit(body, body_len, index, replacement, replacement_len, 0, out, out_len, error, error_len); }
void xenith_json_array_remove(const unsigned char *body, int64_t body_len, int64_t index, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) {
    *out = *error = xenith_empty_text; *out_len = *error_len = 0;
    if (!xenith_json_is_valid(body, body_len)) { xenith_json_result_error("value must be valid JSON", error, error_len); return; }
    if (index < 0) { xenith_json_result_error("JSON array index is out of bounds", error, error_len); return; }
    int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor);
    if (cursor >= body_len || body[cursor++] != '[') { xenith_json_result_error("JSON value is not an array", error, error_len); return; }
    int64_t capacity = body_len + 16, length = 0, current = 0, written = 0;
    char *result = (char *)xenith_text_alloc(capacity);
    if (!result) { xenith_allocation_failure(); return; }
    result[0] = 0; xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"[", 1);
    xenith_json_ws(body, body_len, &cursor);
    while (cursor < body_len && body[cursor] != ']') {
        int64_t start = cursor;
        if (!xenith_json_value(body, body_len, &cursor, 0)) { xenith_release(result); xenith_json_result_error("invalid JSON array", error, error_len); return; }
        int64_t end = cursor;
        if (current != index) {
            if (written++) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1);
            xenith_json_append_n(&result, &length, &capacity, body + start, end - start);
        }
        current++;
        xenith_json_ws(body, body_len, &cursor);
        if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); }
        else break;
    }
    if (index >= current) { xenith_release(result); xenith_json_result_error("JSON array index is out of bounds", error, error_len); return; }
    xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"]", 1);
    if (xenith_error_pending()) { xenith_release(result); return; }
    *out = (unsigned char *)result; *out_len = length;
}
void xenith_json_size(const unsigned char *body, int64_t body_len, int64_t *out, unsigned char **error, int64_t *error_len) { *out = 0; *error = xenith_empty_text; *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_json_result_error("value must be valid JSON", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); unsigned char open = body[cursor]; if (open != '[' && open != '{') { xenith_json_result_error("JSON value is not an array or object", error, error_len); return; } cursor++; xenith_json_ws(body, body_len, &cursor); unsigned char close = open == '[' ? ']' : '}'; while (cursor < body_len && body[cursor] != close) { if (open == '{') { if (!xenith_json_value(body, body_len, &cursor, 0)) return; xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); } if (!xenith_json_value(body, body_len, &cursor, 0)) return; (*out)++; xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } }
void xenith_json_keys(const unsigned char *body, int64_t body_len, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = *error = xenith_empty_text; *out_len = *error_len = 0; if (!xenith_json_is_valid(body, body_len)) { xenith_json_result_error("value must be valid JSON", error, error_len); return; } int64_t cursor = 0; xenith_json_ws(body, body_len, &cursor); if (cursor >= body_len || body[cursor++] != '{') { xenith_json_result_error("JSON value is not an object", error, error_len); return; } int64_t capacity = body_len + 16, length = 0; char *result = (char *)xenith_text_alloc(capacity); if (!result) { xenith_allocation_failure(); return; } result[0] = 0; xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"[", 1); xenith_json_ws(body, body_len, &cursor); int count = 0; while (cursor < body_len && body[cursor] != '}') { int64_t start = cursor; if (!xenith_json_value(body, body_len, &cursor, 0)) break; int64_t end = cursor; if (count++) xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)",", 1); xenith_json_append_n(&result, &length, &capacity, body + start, end - start); xenith_json_ws(body, body_len, &cursor); cursor++; xenith_json_ws(body, body_len, &cursor); if (!xenith_json_value(body, body_len, &cursor, 0)) break; xenith_json_ws(body, body_len, &cursor); if (cursor < body_len && body[cursor] == ',') { cursor++; xenith_json_ws(body, body_len, &cursor); } else break; } xenith_json_append_n(&result, &length, &capacity, (const unsigned char *)"]", 1); if (xenith_error_pending()) { xenith_release(result); return; } *out = (unsigned char *)result; *out_len = length; }
void xenith_json_float(const unsigned char *value, int64_t value_len, double *out, unsigned char **error, int64_t *error_len) {
    *out = 0.0; *error = xenith_empty_text; *error_len = 0;
    if (!xenith_json_is_valid(value, value_len)) { xenith_json_result_error("JSON value is not a number", error, error_len); return; }
    int64_t cursor = 0; xenith_json_ws(value, value_len, &cursor);
    char *buffer = malloc((size_t)(value_len - cursor + 1));
    if (!buffer) { xenith_allocation_failure(); return; }
    memcpy(buffer, value + cursor, (size_t)(value_len - cursor)); buffer[value_len - cursor] = 0;
    char *end = NULL; errno = 0; double parsed = strtod(buffer, &end);
    while (end && (*end == ' ' || *end == '\t' || *end == '\r' || *end == '\n')) end++;
    if (errno || !end || end == buffer || *end || !isfinite(parsed)) { free(buffer); xenith_json_result_error("JSON value is not a finite float", error, error_len); return; }
    free(buffer); *out = parsed;
}
void xenith_json_float_text(double value, unsigned char **out, int64_t *out_len, unsigned char **error, int64_t *error_len) { *out = *error = xenith_empty_text; *out_len = *error_len = 0; if (!isfinite(value)) { xenith_json_result_error("JSON float must be finite", error, error_len); return; } char buffer[64]; int length = snprintf(buffer, sizeof(buffer), "%.17g", value); if (length <= 0 || length >= (int)sizeof(buffer)) { xenith_json_result_error("unable to format JSON float", error, error_len); return; } xenith_text(buffer, length, out, out_len); }
void xenith_fs_write_bytes(const unsigned char *path, int64_t path_len, void *raw, unsigned char **error, int64_t *error_len) { XenithList *bytes = raw; xenith_fs_write(path, path_len, bytes->data, bytes->length, error, error_len); }
void xenith_fs_append_bytes(const unsigned char *path, int64_t path_len, void *raw, unsigned char **error, int64_t *error_len) { XenithList *bytes = raw; xenith_fs_append(path, path_len, bytes->data, bytes->length, error, error_len); }
void xenith_fs_read_bytes(const unsigned char *path, int64_t path_len, void **data, unsigned char **error, int64_t *error_len) { unsigned char *raw = xenith_empty_text; int64_t length = 0; *error = xenith_empty_text; *error_len = 0; xenith_fs_read(path, path_len, &raw, &length, error, error_len); if (*error_len == 0 && !xenith_error_pending()) { *data = xenith_bytes_new(raw, length); xenith_release(raw); } else { *data = xenith_list_new(0, 1); xenith_release(raw); } }
int32_t xenith_list_len(void *raw) { return (int32_t)((XenithList *)raw)->length; }
int32_t xenith_map_len(void *raw) { return (int32_t)((XenithMap *)raw)->length; }
// The key may be used after the map is gone, so the program gets a reference of its own.
const unsigned char *xenith_map_key_at(void *raw, int64_t index) { XenithMap *map = raw; if (index < 0 || index >= map->length) { xenith_raise_index(); return xenith_empty_text; } xenith_retain((void *)map->entries[index].key); return map->entries[index].key; }
int64_t xenith_map_key_len_at(void *raw, int64_t index) { XenithMap *map = raw; if (index < 0 || index >= map->length) { const unsigned char message[] = "index out of bounds"; const unsigned char code[] = "XEN004"; const unsigned char name[] = "Index Out of Bounds"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); return 0; } return map->entries[index].key_len; }
// `append(list, value)`: a new list, with its own references to the elements.
void *xenith_list_append(void *raw, int64_t width, const void *value, const XenithDescriptor *descriptor) {
    XenithList *old = raw;
    XenithList *list = xenith_list_new(old->length + 1, width);
    if (xenith_error_pending()) return list;
    if (old->length) memcpy(list->data, old->data, (size_t)(old->length * width));
    memcpy(list->data + old->length * width, value, (size_t)width);
    xenith_set_descriptor(list, descriptor);
    if (descriptor) for (int64_t i = 0; i < list->length; i++) xenith_retain_value(descriptor, list->data + i * width);
    return list;
}
// The program that loads a library sets this, to provide its external functions.
void (*xenith_host)(int64_t function, void **arguments, void *result) = NULL;
void xenith_host_call(int64_t function, void **arguments, void *result) {
    if (!xenith_host) { xenith_raise("external functions only work in a library that another program has loaded", "XEN000", "Missing Host"); return; }
    xenith_host(function, arguments, result);
}
// `list = append(list, value)`: takes over the caller's reference and returns one. A
// list that nothing else uses grows in place, with room for more.
void *xenith_list_push(void *raw, int64_t width, const void *value, const XenithDescriptor *descriptor) {
    XenithList *list = raw;
    XenithRcHeader *header = xenith_rc_find(list);
    if (!header && !list->length) {
        // An empty list in the source. More elements are likely to follow this one.
        list = xenith_list_new(8, width);
        if (xenith_error_pending()) return raw;
        list->length = 0;
        header = (XenithRcHeader *)list - 1; header->capacity = 8;
    }
    if (!header || header->references != 1 || list->width != width) {
        void *copy = xenith_list_append(raw, width, value, descriptor);
        if (xenith_error_pending()) return raw;
        xenith_release(raw);
        return copy;
    }
    if (list->length >= header->capacity) {
        int64_t capacity = list->length < 4 ? 8 : list->length * 2;
        if (width && capacity > (INT64_MAX - 4096) / width) { xenith_allocation_failure(); return raw; }
        header = xenith_object_grow(header, (int64_t)sizeof(XenithList) + capacity * width);
        if (!header) { xenith_allocation_failure(); return raw; }
        header->capacity = capacity;
        list = (XenithList *)(header + 1);
    }
    memcpy(list->data + list->length * width, value, (size_t)width);
    xenith_set_descriptor(list, descriptor);
    xenith_retain_value(descriptor, value);
    list->length += 1;
    return list;
}
static int64_t xenith_map_call_i64(int64_t callback, int64_t environment, int64_t count, const int64_t *lane) { switch (count) { case 0: return ((int64_t (*)(int64_t))(intptr_t)callback)(environment); case 1: return ((int64_t (*)(int64_t, int64_t))(intptr_t)callback)(environment, lane[0]); case 2: return ((int64_t (*)(int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1]); case 3: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2]); case 4: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3]); case 5: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4]); case 6: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5]); case 7: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6]); default: return ((int64_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6], lane[7]); } }
static int32_t xenith_map_call_i32(int64_t callback, int64_t environment, int64_t count, const int64_t *lane) { switch (count) { case 0: return ((int32_t (*)(int64_t))(intptr_t)callback)(environment); case 1: return ((int32_t (*)(int64_t, int64_t))(intptr_t)callback)(environment, lane[0]); case 2: return ((int32_t (*)(int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1]); case 3: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2]); case 4: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3]); case 5: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4]); case 6: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5]); case 7: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6]); default: return ((int32_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6], lane[7]); } }
static void xenith_map_load_lanes(unsigned char *value, int64_t count, const int64_t *offsets, const int64_t *widths, int64_t *lane) { for (int64_t i = 0; i < count; i++) { if (widths[i] == 1) { uint8_t byte = 0; memcpy(&byte, value + offsets[i], 1); lane[i] = byte; } else if (widths[i] == 4) { int32_t word = 0; memcpy(&word, value + offsets[i], 4); lane[i] = word; } else if (widths[i] == 8) memcpy(&lane[i], value + offsets[i], 8); else lane[i] = 0; } }
#if defined(__aarch64__)
static void xenith_map_call_string(unsigned char *out, size_t out_size, int64_t callback, int64_t environment, int64_t count, const int64_t *lane) { XenithIndirectResult value; if (out_size > sizeof(value)) out_size = sizeof(value); switch (count) { case 0: value = ((XenithIndirectResult (*)(int64_t))(intptr_t)callback)(environment); break; case 1: value = ((XenithIndirectResult (*)(int64_t, int64_t))(intptr_t)callback)(environment, lane[0]); break; case 2: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1]); break; case 3: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2]); break; case 4: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3]); break; case 5: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4]); break; case 6: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5]); break; case 7: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6]); break; default: value = ((XenithIndirectResult (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6], lane[7]); break; } memcpy(out, &value, out_size); }
#else
static void xenith_map_call_string(unsigned char *out, size_t out_size, int64_t callback, int64_t environment, int64_t count, const int64_t *lane) { (void)out_size; switch (count) { case 0: ((void (*)(unsigned char *, int64_t))(intptr_t)callback)(out, environment); break; case 1: ((void (*)(unsigned char *, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0]); break; case 2: ((void (*)(unsigned char *, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1]); break; case 3: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2]); break; case 4: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2], lane[3]); break; case 5: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2], lane[3], lane[4]); break; case 6: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5]); break; case 7: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6]); break; default: ((void (*)(unsigned char *, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(out, environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6], lane[7]); break; } }
#endif
static const XenithDescriptor *xenith_list_descriptor(void *raw) { XenithRcHeader *header = xenith_rc_find(raw); return header ? header->descriptor : NULL; }
// A function releases its parameters, so an element gets a reference for that first.
static void xenith_retain_element(XenithList *list, int64_t i) { xenith_retain_value(xenith_list_descriptor(list), list->data + i * list->width); }
void *xenith_list_map_lanes_string(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 16); if (xenith_error_pending()) return output; xenith_set_descriptor(output, &xenith_text_elements); int64_t lane[8] = {0}; for (int64_t i = 0; i < input->length; i++) { xenith_retain_element(input, i); xenith_map_load_lanes(input->data + i * input->width, count, offsets, widths, lane); unsigned char result[16] = {0}; xenith_map_call_string(result, sizeof(result), callback, environment, count, lane); if (xenith_error_pending()) return output; unsigned char *mapped = NULL; int64_t mapped_length = 0; memcpy(&mapped, result, 8); memcpy(&mapped_length, result + 8, 8); if (mapped_length < 0 || (mapped_length && !mapped)) { xenith_allocation_failure(); return output; } memcpy(output->data + i * 16, &mapped, 8); memcpy(output->data + i * 16 + 8, &mapped_length, 8); } return output; }
void *xenith_list_map_lanes_raw(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths, int64_t output_width, const XenithDescriptor *descriptor) { XenithList *input = raw; if (output_width < 0 || output_width > 128) { xenith_allocation_failure(); return &xenith_error_list; } XenithList *output = xenith_list_new(input->length, output_width); if (xenith_error_pending()) return output; xenith_set_descriptor(output, descriptor); int64_t lane[8] = {0}; for (int64_t i = 0; i < input->length; i++) { xenith_retain_element(input, i); xenith_map_load_lanes(input->data + i * input->width, count, offsets, widths, lane); unsigned char result[128] = {0}; xenith_map_call_string(result, sizeof(result), callback, environment, count, lane); if (xenith_error_pending()) return output; memcpy(output->data + i * output_width, result, (size_t)output_width); } return output; }
void *xenith_list_map_lanes_i64(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 8); if (xenith_error_pending()) return output; int64_t lane[8] = {0}; for (int64_t i = 0; i < input->length; i++) { xenith_retain_element(input, i); xenith_map_load_lanes(input->data + i * input->width, count, offsets, widths, lane); int64_t mapped = xenith_map_call_i64(callback, environment, count, lane); if (xenith_error_pending()) return output; memcpy(output->data + i * 8, &mapped, 8); } return output; }
void *xenith_list_map_lanes_i32(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 4); if (xenith_error_pending()) return output; int64_t lane[8] = {0}; for (int64_t i = 0; i < input->length; i++) { xenith_retain_element(input, i); xenith_map_load_lanes(input->data + i * input->width, count, offsets, widths, lane); int32_t mapped = xenith_map_call_i32(callback, environment, count, lane); if (xenith_error_pending()) return output; memcpy(output->data + i * 4, &mapped, 4); } return output; }
void *xenith_list_map_i32(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 4); if (xenith_error_pending()) return output; int32_t (*call)(int64_t, int32_t) = (int32_t (*)(int64_t, int32_t))(intptr_t)callback; for (int64_t i = 0; i < input->length; i++) { int32_t value = 0; memcpy(&value, input->data + i * input->width, 4); int32_t mapped = call(environment, value); if (xenith_error_pending()) return output; memcpy(output->data + i * 4, &mapped, 4); } return output; }
void *xenith_list_map_i64(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 8); if (xenith_error_pending()) return output; int64_t (*call)(int64_t, int64_t) = (int64_t (*)(int64_t, int64_t))(intptr_t)callback; for (int64_t i = 0; i < input->length; i++) { int64_t value = 0; memcpy(&value, input->data + i * input->width, 8); int64_t mapped = call(environment, value); if (xenith_error_pending()) return output; memcpy(output->data + i * 8, &mapped, 8); } return output; }
void *xenith_bytes_map_i32(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int32_t (*call)(int64_t, int32_t) = (int32_t (*)(int64_t, int32_t))(intptr_t)callback; XenithList *output = xenith_list_new(input->length, 1); if (xenith_error_pending()) return output; for (int64_t i = 0; i < input->length; i++) { int32_t mapped = call(environment, input->data[i]); if (xenith_error_pending()) return output; if (mapped < 0 || mapped > 255) { const unsigned char message[] = "byte value must be between 0 and 255"; const unsigned char code[] = "XEN018"; const unsigned char name[] = "Invalid Byte Value"; xenith_error_raise(message, sizeof(message) - 1, code, sizeof(code) - 1, name, sizeof(name) - 1); return output; } output->data[i] = (unsigned char)mapped; } return output; }
void *xenith_bytes_filter_i32(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int8_t (*call)(int64_t, int32_t) = (int8_t (*)(int64_t, int32_t))(intptr_t)callback; XenithList *output = xenith_list_new(0, input->width); const XenithDescriptor *descriptor = xenith_list_descriptor(input); for (int64_t i = 0; i < input->length && !xenith_error_pending(); i++) { const unsigned char *element = input->data + i * input->width; if (call(environment, *element) && !xenith_error_pending()) output = xenith_list_push(output, input->width, element, descriptor); } return output; }
int32_t xenith_bytes_find_i32(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int8_t (*call)(int64_t, int32_t) = (int8_t (*)(int64_t, int32_t))(intptr_t)callback; for (int64_t i = 0; i < input->length; i++) { if (call(environment, input->data[i])) return (int32_t)i; if (xenith_error_pending()) return -1; } return -1; }
int8_t xenith_bytes_contains_i32(void *raw, int32_t needle) { XenithList *input = raw; if (needle < 0 || needle > 255) return 0; for (int64_t i = 0; i < input->length; i++) if (input->data[i] == (unsigned char)needle) return 1; return 0; }
void *xenith_list_map_string(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; XenithList *output = xenith_list_new(input->length, 16); if (xenith_error_pending()) return output; xenith_set_descriptor(output, &xenith_text_elements); for (int64_t i = 0; i < input->length; i++) { xenith_retain_element(input, i); unsigned char *value = input->data + i * input->width; unsigned char *pointer = NULL; int64_t length = 0; memcpy(&pointer, value, 8); memcpy(&length, value + 8, 8); unsigned char result[16] = {0}; int64_t lanes[2] = { (int64_t)(intptr_t)pointer, length }; xenith_map_call_string(result, sizeof(result), callback, environment, 2, lanes); if (xenith_error_pending()) return output; unsigned char *mapped = NULL; int64_t mapped_length = 0; memcpy(&mapped, result, 8); memcpy(&mapped_length, result + 8, 8); if (mapped_length < 0 || (mapped_length && !mapped)) { xenith_allocation_failure(); return output; } memcpy(output->data + i * 16, &mapped, 8); memcpy(output->data + i * 16 + 8, &mapped_length, 8); } return output; }
void *xenith_list_filter_i32(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int8_t (*call)(int64_t, int32_t) = (int8_t (*)(int64_t, int32_t))(intptr_t)callback; XenithList *output = xenith_list_new(0, input->width); const XenithDescriptor *descriptor = xenith_list_descriptor(input); for (int64_t i = 0; i < input->length && !xenith_error_pending(); i++) { const unsigned char *element = input->data + i * input->width; int32_t value; memcpy(&value, element, 4); if (call(environment, value) && !xenith_error_pending()) output = xenith_list_push(output, input->width, element, descriptor); } return output; }
void *xenith_list_filter_i64(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int8_t (*call)(int64_t, int64_t) = (int8_t (*)(int64_t, int64_t))(intptr_t)callback; XenithList *output = xenith_list_new(0, input->width); const XenithDescriptor *descriptor = xenith_list_descriptor(input); for (int64_t i = 0; i < input->length && !xenith_error_pending(); i++) { const unsigned char *element = input->data + i * input->width; int64_t value; memcpy(&value, element, 8); if (call(environment, value) && !xenith_error_pending()) output = xenith_list_push(output, input->width, element, descriptor); } return output; }
int8_t xenith_list_contains_bool(void *raw, int8_t needle) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) { int8_t value = 0; memcpy(&value, list->data + i * list->width, 1); if (value == needle) return 1; } return 0; }
int8_t xenith_list_contains_i32(void *raw, int32_t needle) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) { int32_t value = 0; memcpy(&value, list->data + i * list->width, 4); if (value == needle) return 1; } return 0; }
int8_t xenith_list_contains_lanes(void *raw, const unsigned char *needle, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *list = raw; if (count < 0 || count > 8) return 0; for (int64_t i = 0; i < list->length; i++) { unsigned char *value = list->data + i * list->width; int8_t equal = 1; for (int64_t lane = 0; lane < count; lane++) { int64_t width = widths[lane]; if ((width != 1 && width != 4 && width != 8) || memcmp(value + offsets[lane], needle + offsets[lane], (size_t)width)) { equal = 0; break; } } if (equal) return 1; } return 0; }
int8_t xenith_list_contains_managed(void *raw, const unsigned char *needle, int64_t count, const int64_t *offsets, const int64_t *widths, const int64_t *kinds) { XenithList *list = raw; if (count < 0 || count > 8) return 0; for (int64_t i = 0; i < list->length; i++) { unsigned char *value = list->data + i * list->width; int8_t equal = 1; for (int64_t lane = 0; lane < count; lane++) { int64_t width = widths[lane]; if (kinds[lane] == 1) { void *left = NULL; void *right = NULL; int64_t left_len = 0; int64_t right_len = 0; memcpy(&left, value + offsets[lane], 8); memcpy(&right, needle + offsets[lane], 8); memcpy(&left_len, value + offsets[lane] + 8, 8); memcpy(&right_len, needle + offsets[lane] + 8, 8); if (left_len != right_len || (left_len && (!left || !right || memcmp(left, right, (size_t)left_len)))) { equal = 0; break; } } else if ((width != 1 && width != 2 && width != 4 && width != 8) || memcmp(value + offsets[lane], needle + offsets[lane], (size_t)width)) { equal = 0; break; } } if (equal) return 1; } return 0; }
int8_t xenith_list_contains_string(void *raw, const unsigned char *needle, int64_t needle_len) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) { unsigned char *value = list->data + i * list->width; unsigned char *pointer = NULL; int64_t length = 0; memcpy(&pointer, value, 8); memcpy(&length, value + 8, 8); if (length == needle_len && !memcmp(pointer, needle, (size_t)length)) return 1; } return 0; }
int32_t xenith_list_find_i32(void *raw, int64_t callback, int64_t environment) { XenithList *list = raw; int8_t (*call)(int64_t, int32_t) = (int8_t (*)(int64_t, int32_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { int32_t value = 0; memcpy(&value, list->data + i * list->width, 4); if (call(environment, value)) return (int32_t)i; if (xenith_error_pending()) return -1; } return -1; }
int32_t xenith_list_find_i64(void *raw, int64_t callback, int64_t environment) { XenithList *list = raw; int8_t (*call)(int64_t, int64_t) = (int8_t (*)(int64_t, int64_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { int64_t value = 0; memcpy(&value, list->data + i * list->width, 8); if (call(environment, value)) return (int32_t)i; if (xenith_error_pending()) return -1; } return -1; }
int32_t xenith_list_find_string(void *raw, int64_t callback, int64_t environment) { XenithList *list = raw; int8_t (*call)(int64_t, const unsigned char *, int64_t) = (int8_t (*)(int64_t, const unsigned char *, int64_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { unsigned char *value = list->data + i * list->width; unsigned char *pointer = NULL; int64_t length = 0; memcpy(&pointer, value, 8); memcpy(&length, value + 8, 8); xenith_retain(pointer); if (call(environment, pointer, length)) return (int32_t)i; if (xenith_error_pending()) return -1; } return -1; }
static int8_t xenith_call_lanes(int64_t callback, int64_t environment, unsigned char *value, int64_t count, const int64_t *offsets, const int64_t *widths) { int64_t lane[8] = {0}; if (count < 0 || count > 8) return 0; for (int64_t i = 0; i < count; i++) { int64_t width = widths[i]; if (width == 1) { uint8_t byte = 0; memcpy(&byte, value + offsets[i], 1); lane[i] = byte; } else if (width == 4) { int32_t word = 0; memcpy(&word, value + offsets[i], 4); lane[i] = word; } else if (width == 8) memcpy(&lane[i], value + offsets[i], 8); else return 0; } switch (count) { case 0: return ((int8_t (*)(int64_t))(intptr_t)callback)(environment); case 1: return ((int8_t (*)(int64_t, int64_t))(intptr_t)callback)(environment, lane[0]); case 2: return ((int8_t (*)(int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1]); case 3: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2]); case 4: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3]); case 5: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4]); case 6: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5]); case 7: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6]); default: return ((int8_t (*)(int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t))(intptr_t)callback)(environment, lane[0], lane[1], lane[2], lane[3], lane[4], lane[5], lane[6], lane[7]); } }
int32_t xenith_list_find_lanes(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) { xenith_retain_element(list, i); if (xenith_call_lanes(callback, environment, list->data + i * list->width, count, offsets, widths)) return (int32_t)i; if (xenith_error_pending()) return -1; } return -1; }
int8_t xenith_list_reduce_bool(void *raw, int8_t accumulator, int64_t callback, int64_t environment) { XenithList *list = raw; int8_t (*call)(int64_t, int8_t, int8_t) = (int8_t (*)(int64_t, int8_t, int8_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { int8_t value = 0; memcpy(&value, list->data + i * list->width, 1); accumulator = call(environment, accumulator, value); if (xenith_error_pending()) return 0; } return accumulator; }
int32_t xenith_list_reduce_i32(void *raw, int32_t accumulator, int64_t callback, int64_t environment) { XenithList *list = raw; int32_t (*call)(int64_t, int32_t, int32_t) = (int32_t (*)(int64_t, int32_t, int32_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { int32_t value = 0; memcpy(&value, list->data + i * list->width, 4); accumulator = call(environment, accumulator, value); if (xenith_error_pending()) return 0; } return accumulator; }
int64_t xenith_list_reduce_i64(void *raw, int64_t accumulator, int64_t callback, int64_t environment) { XenithList *list = raw; int64_t (*call)(int64_t, int64_t, int64_t) = (int64_t (*)(int64_t, int64_t, int64_t))(intptr_t)callback; for (int64_t i = 0; i < list->length; i++) { int64_t value = 0; memcpy(&value, list->data + i * list->width, 8); accumulator = call(environment, accumulator, value); if (xenith_error_pending()) return 0; } return accumulator; }
void *xenith_list_filter_string(void *raw, int64_t callback, int64_t environment) { XenithList *input = raw; int8_t (*call)(int64_t, const unsigned char *, int64_t) = (int8_t (*)(int64_t, const unsigned char *, int64_t))(intptr_t)callback; XenithList *output = xenith_list_new(0, input->width); const XenithDescriptor *descriptor = xenith_list_descriptor(input); for (int64_t i = 0; i < input->length && !xenith_error_pending(); i++) { const unsigned char *element = input->data + i * input->width; unsigned char *text; int64_t length; memcpy(&text, element, 8); memcpy(&length, element + 8, 8); xenith_retain(text); if (call(environment, text, length) && !xenith_error_pending()) output = xenith_list_push(output, input->width, element, descriptor); } return output; }
void *xenith_list_filter_lanes(void *raw, int64_t callback, int64_t environment, int64_t count, const int64_t *offsets, const int64_t *widths) { XenithList *input = raw; XenithList *output = xenith_list_new(0, input->width); const XenithDescriptor *descriptor = xenith_list_descriptor(input); for (int64_t i = 0; i < input->length && !xenith_error_pending(); i++) { const unsigned char *element = input->data + i * input->width; xenith_retain_element(input, i); if (xenith_call_lanes(callback, environment, (unsigned char *)element, count, offsets, widths) && !xenith_error_pending()) output = xenith_list_push(output, input->width, element, descriptor); } return output; }
// `remove(map, key)`: the entries after the key move up, so the others keep their order.
int32_t xenith_map_remove(void *raw, const unsigned char *key, int64_t key_len) {
    XenithMap *map = raw;
    int64_t position = xenith_map_find(map, key, key_len);
    if (position < 0) return 0;
    if (map->index && map->indexed < map->length) xenith_map_drop_index(map); // Another entry may have the key.
    if (map->index) {
        int64_t mask = map->index_size - 1, hole = xenith_map_slot(map, key, key_len, map->entries[position].hash);
        for (int64_t slot = (hole + 1) & mask; map->index[slot]; slot = (slot + 1) & mask) {
            int64_t home = (int64_t)(map->entries[map->index[slot] - 1].hash & (uint64_t)mask);
            if (((slot - home) & mask) >= ((slot - hole) & mask)) { map->index[hole] = map->index[slot]; hole = slot; }
        }
        map->index[hole] = 0; map->indexed--;
        if (position < map->length - 1) for (int64_t slot = 0; slot < map->index_size; slot++) if (map->index[slot] > position + 1) map->index[slot]--;
    }
    XenithMapEntry removed = map->entries[position];
    map->length--;
    memmove(&map->entries[position], &map->entries[position + 1], (size_t)(map->length - position) * sizeof(XenithMapEntry));
    if (removed.value) xenith_release_value(xenith_map_descriptor(map), removed.value);
    xenith_release((void *)removed.key); xenith_map_value_free(map, removed.value);
    return 1;
}
int8_t xenith_map_contains(void *raw, const unsigned char *key, int64_t key_len) { return xenith_map_find(raw, key, key_len) >= 0; }
// More of `check::host_functions`.
static const unsigned char *xenith_find(const unsigned char *data, int64_t length, const unsigned char *part, int64_t part_length) {
    if (part_length == 0) return data;
    const unsigned char *end = data + length;
    while (end - data >= part_length) {
        data = memchr(data, part[0], (size_t)(end - data - part_length + 1));
        if (!data) return NULL;
        if (!memcmp(data, part, (size_t)part_length)) return data;
        data++;
    }
    return NULL;
}
// Whether the bytes are UTF-8: no character is cut off, written longer than it has to be, a
// surrogate or above U+10FFFF.
static int xenith_is_utf8(const unsigned char *data, int64_t length) {
    int64_t i = 0;
    while (i < length) {
        uint64_t eight;
        if (length - i >= 8 && (memcpy(&eight, data + i, 8), !(eight & 0x8080808080808080ull))) { i += 8; continue; }
        unsigned char first = data[i];
        if (first < 0x80) { i++; continue; }
        int more = first >= 0xC2 && first <= 0xDF ? 1 : (first & 0xF0) == 0xE0 ? 2 : first >= 0xF0 && first <= 0xF4 ? 3 : 0;
        if (!more || length - i <= more) return 0;
        for (int j = 1; j <= more; j++) if ((data[i + j] & 0xC0) != 0x80) return 0;
        unsigned char second = data[i + 1];
        if ((first == 0xE0 && second < 0xA0) || (first == 0xED && second > 0x9F) || (first == 0xF0 && second < 0x90) || (first == 0xF4 && second > 0x8F)) return 0;
        i += more + 1;
    }
    return 1;
}
static int xenith_is_space(unsigned char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }
static int xenith_range_fits(int64_t start, int64_t end, int64_t length) { if (start >= 0 && start <= end && end <= length) return 1; xenith_raise("the range is outside the value", "XEN004", "Index Out of Bounds"); return 0; }
void xenith_bytes(const unsigned char *text, int64_t length, int64_t *out) { out[0] = (int64_t)(intptr_t)xenith_bytes_new(text, length); }
void xenith_host_text_from_bytes(void *raw, int64_t *out) { XenithList *bytes = raw; int valid = xenith_is_utf8(bytes->data, bytes->length); xenith_host_text(out, bytes->data, valid ? bytes->length : 0); out[2] = valid; }
void xenith_host_text_contains(const unsigned char *text, int64_t length, const unsigned char *part, int64_t part_length, int64_t *out) { out[0] = xenith_find(text, length, part, part_length) != NULL; }
static int64_t xenith_index_of(const unsigned char *data, int64_t length, const unsigned char *part, int64_t part_length, int64_t start) {
    if (!xenith_range_fits(start, length, length)) return -1;
    const unsigned char *found = xenith_find(data + start, length - start, part, part_length);
    return found ? found - data : -1;
}
void xenith_host_text_index_of(const unsigned char *text, int64_t length, const unsigned char *part, int64_t part_length, int64_t start, int64_t *out) { out[0] = xenith_index_of(text, length, part, part_length, start); }
// The characters of a text. Bytes that are not UTF-8 each become U+FFFD.
static int64_t xenith_utf8_next(const unsigned char *text, int64_t length, uint32_t *out) {
    unsigned char first = text[0]; int64_t size = first < 0x80 ? 1 : (first & 0xE0) == 0xC0 ? 2 : (first & 0xF0) == 0xE0 ? 3 : (first & 0xF8) == 0xF0 ? 4 : 0;
    uint32_t value = size == 1 ? first : size == 2 ? first & 0x1F : size == 3 ? first & 0x0F : first & 0x07;
    if (!size || size > length) { *out = 0xFFFD; return 1; }
    for (int64_t i = 1; i < size; i++) { if ((text[i] & 0xC0) != 0x80) { *out = 0xFFFD; return 1; } value = value << 6 | (text[i] & 0x3F); }
    static const uint32_t least[] = { 0, 0, 0x80, 0x800, 0x10000 };
    if (value < least[size] || !xenith_is_character(value)) { *out = 0xFFFD; return 1; }
    *out = value; return size;
}
void xenith_host_text_chars(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    int64_t count = 0; uint32_t character;
    for (int64_t at = 0; at < length; at += xenith_utf8_next(text + at, length - at, &character)) count++;
    XenithList *list = xenith_list_new(count, 4);
    if (xenith_error_pending()) return;
    count = 0;
    for (int64_t at = 0; at < length; count++) { at += xenith_utf8_next(text + at, length - at, &character); memcpy(list->data + count * 4, &character, 4); }
    out[0] = (int64_t)(intptr_t)list;
}
void xenith_host_text_split(const unsigned char *text, int64_t length, const unsigned char *separator, int64_t separator_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    if (!separator_length) { xenith_raise("the separator to split at is empty", "XEN300", "Text Error"); return; }
    int64_t count = 1; const unsigned char *end = text + length, *found;
    for (const unsigned char *at = text; (found = xenith_find(at, end - at, separator, separator_length)); at = found + separator_length) count++;
    XenithList *list = xenith_list_new(count, 16);
    if (xenith_error_pending()) return;
    // Should there be no room for a part, the ones that aren't there yet are released, too.
    for (int64_t i = 0; i < count; i++) xenith_put_text(list->data + i * 16, NULL, 0);
    xenith_set_descriptor(list, &xenith_text_elements);
    out[0] = (int64_t)(intptr_t)list;
    for (int64_t i = 0; i < count; i++) {
        found = xenith_find(text, end - text, separator, separator_length);
        if (!found || i == count - 1) found = end;
        xenith_put_text(list->data + i * 16, text, found - text);
        text = found + separator_length;
    }
}
void xenith_host_text_join(void *raw, const unsigned char *separator, int64_t separator_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    XenithList *parts = raw; int64_t length = 0;
    for (int64_t i = 0; i < parts->length; i++) { int64_t part[2]; memcpy(part, parts->data + i * 16, 16); if (__builtin_add_overflow(length, part[1] + (i ? separator_length : 0), &length)) { xenith_allocation_failure(); return; } }
    if (!length) return;
    unsigned char *text = xenith_text_alloc(length);
    if (!text) return;
    out[0] = (int64_t)(intptr_t)text; out[1] = length;
    for (int64_t i = 0; i < parts->length; i++) {
        int64_t part[2]; memcpy(part, parts->data + i * 16, 16);
        if (i) { memcpy(text, separator, (size_t)separator_length); text += separator_length; }
        memcpy(text, (const void *)(intptr_t)part[0], (size_t)part[1]); text += part[1];
    }
}
void xenith_host_text_slice(const unsigned char *text, int64_t length, int64_t start, int64_t end, int64_t *out) {
    xenith_host_text(out, NULL, 0);
    if (!xenith_range_fits(start, end, length)) return;
    if ((start < length && (text[start] & 0xC0) == 0x80) || (end < length && (text[end] & 0xC0) == 0x80)) { xenith_raise("the range cuts a character in two", "XEN004", "Index Out of Bounds"); return; }
    xenith_host_text(out, text + start, end - start);
}
void xenith_host_text_trim(const unsigned char *text, int64_t length, int64_t *out) { while (length && xenith_is_space(text[0])) { text++; length--; } while (length && xenith_is_space(text[length - 1])) length--; xenith_host_text(out, text, length); }
void xenith_host_text_starts_with(const unsigned char *text, int64_t length, const unsigned char *part, int64_t part_length, int64_t *out) { out[0] = length >= part_length && !memcmp(text, part, (size_t)part_length); }
void xenith_host_text_ends_with(const unsigned char *text, int64_t length, const unsigned char *part, int64_t part_length, int64_t *out) { out[0] = length >= part_length && !memcmp(text + length - part_length, part, (size_t)part_length); }
static void xenith_text_case(const unsigned char *text, int64_t length, unsigned char first, int64_t *out) { xenith_host_text(out, text, length); if (xenith_error_pending()) return; unsigned char *own = (unsigned char *)(intptr_t)out[0]; for (int64_t i = 0; i < out[1]; i++) own[i] ^= (unsigned char)(own[i] - first) < 26 ? 32 : 0; }
void xenith_host_text_lower(const unsigned char *text, int64_t length, int64_t *out) { xenith_text_case(text, length, 'A', out); }
void xenith_host_text_upper(const unsigned char *text, int64_t length, int64_t *out) { xenith_text_case(text, length, 'a', out); }
void xenith_host_text_replace(const unsigned char *text, int64_t length, const unsigned char *from, int64_t from_length, const unsigned char *to, int64_t to_length, int64_t *out) {
    xenith_host_text(out, NULL, 0);
    if (!from_length) { xenith_raise("the text to replace is empty", "XEN300", "Text Error"); return; }
    int64_t count = 0, size; const unsigned char *end = text + length, *found;
    for (const unsigned char *at = text; (found = xenith_find(at, end - at, from, from_length)); at = found + from_length) count++;
    if (__builtin_mul_overflow(count, to_length - from_length, &size) || __builtin_add_overflow(size, length, &size)) { xenith_allocation_failure(); return; }
    if (!size) return;
    unsigned char *result = xenith_text_alloc(size);
    if (!result) return;
    out[0] = (int64_t)(intptr_t)result; out[1] = size;
    while ((found = xenith_find(text, end - text, from, from_length))) {
        memcpy(result, text, (size_t)(found - text)); result += found - text;
        memcpy(result, to, (size_t)to_length); result += to_length;
        text = found + from_length;
    }
    memcpy(result, text, (size_t)(end - text));
}
void xenith_host_text_parse_i64(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = out[1] = 0;
    int64_t value = 0, i = length && (text[0] == '-' || text[0] == '+');
    if (i == length) return;
    for (int negative = text[0] == '-'; i < length; i++) if (text[i] < '0' || text[i] > '9' || __builtin_mul_overflow(value, 10, &value) || __builtin_add_overflow(value, negative ? '0' - text[i] : text[i] - '0', &value)) return;
    out[0] = value; out[1] = 1;
}
void xenith_host_text_parse_float(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = out[1] = 0;
    // strtod also takes spaces, hexadecimal numbers, "inf" and "nan".
    char buffer[512]; int digits = 0;
    if (length <= 0 || length >= (int64_t)sizeof(buffer)) return;
    for (int64_t i = 0; i < length; i++) { unsigned char c = text[i]; if (c >= '0' && c <= '9') digits = 1; else if (c != '+' && c != '-' && c != '.' && c != 'e' && c != 'E') return; }
    if (!digits) return;
    memcpy(buffer, text, (size_t)length); buffer[length] = 0;
    char *end; double value = strtod(buffer, &end);
    if (*end || isinf(value)) return;
    memcpy(out, &value, 8); out[1] = 1;
}
void xenith_host_bytes_add(void *left, void *right, int64_t *out) {
    XenithList *a = left, *b = right, *bytes = xenith_list_new(a->length + b->length, 1);
    out[0] = (int64_t)(intptr_t)bytes;
    if (xenith_error_pending()) return;
    memcpy(bytes->data, a->data, (size_t)a->length); memcpy(bytes->data + a->length, b->data, (size_t)b->length);
}
void xenith_host_bytes_join(void *raw, int64_t *out) {
    XenithList *parts = raw; int64_t length = 0;
    for (int64_t i = 0; i < parts->length; i++) { XenithList *part; memcpy(&part, parts->data + i * parts->width, 8); length += part->length; }
    XenithList *bytes = xenith_list_new(length, 1); out[0] = (int64_t)(intptr_t)bytes; if (xenith_error_pending()) return;
    int64_t used = 0;
    for (int64_t i = 0; i < parts->length; i++) { XenithList *part; memcpy(&part, parts->data + i * parts->width, 8); memcpy(bytes->data + used, part->data, (size_t)part->length); used += part->length; }
}
void xenith_host_bytes_xor(void *raw, void *raw_key, int64_t *out) {
    XenithList *data = raw, *key = raw_key;
    if (!key->length) { out[0] = (int64_t)(intptr_t)&xenith_error_list; xenith_raise("the key has no bytes", "XEN300", "Bytes Error"); return; }
    XenithList *bytes = xenith_list_new(data->length, 1); out[0] = (int64_t)(intptr_t)bytes; if (xenith_error_pending()) return;
    for (int64_t i = 0, at = 0; i < data->length; i++) { bytes->data[i] = data->data[i] ^ key->data[at]; if (++at == key->length) at = 0; }
}
// A whole number as `size` bytes, which hold it with or without a sign.
void xenith_host_bytes_of_i64(int64_t value, int64_t size, int64_t little, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    if (size < 1 || size > 8) { xenith_raise("a number takes 1 to 8 bytes", "XEN300", "Bytes Error"); return; }
    if (size < 8 && (value < -((int64_t)1 << (size * 8 - 1)) || value >= (int64_t)1 << (size * 8))) { xenith_raise("the number needs more bytes", "XEN300", "Bytes Error"); return; }
    XenithList *bytes = xenith_list_new(size, 1); out[0] = (int64_t)(intptr_t)bytes; if (xenith_error_pending()) return;
    for (int64_t i = 0; i < size; i++) bytes->data[little ? i : size - 1 - i] = (unsigned char)((uint64_t)value >> (8 * i));
}
void xenith_host_bytes_to_i64(void *raw, int64_t start, int64_t size, int64_t little, int64_t *out) {
    XenithList *bytes = raw; out[0] = 0;
    if (size < 1 || size > 8 || start < 0 || start > bytes->length - size) { xenith_raise("there is no number at this place", "XEN300", "Bytes Error"); return; }
    uint64_t value = 0;
    for (int64_t i = 0; i < size; i++) value = value << 8 | bytes->data[start + (little ? size - 1 - i : i)];
    out[0] = (int64_t)value;
}
void xenith_host_bytes_of_float(double value, int64_t little, int64_t *out) { int64_t bits; memcpy(&bits, &value, 8); xenith_host_bytes_of_i64(bits, 8, little, out); }
void xenith_host_bytes_to_float(void *raw, int64_t start, int64_t size, int64_t little, int64_t *out) {
    if (size != 4 && size != 8) { out[0] = 0; xenith_raise("a float takes 4 or 8 bytes", "XEN300", "Bytes Error"); return; }
    xenith_host_bytes_to_i64(raw, start, size, little, out);
    if (size == 4) { uint32_t bits = (uint32_t)out[0]; float small; memcpy(&small, &bits, 4); double value = small; memcpy(out, &value, 8); }
}
void xenith_host_bytes_from_list(void *raw, int64_t *out) {
    XenithList *values = raw, *bytes = xenith_list_new(values->length, 1);
    out[0] = (int64_t)(intptr_t)bytes;
    if (xenith_error_pending()) return;
    for (int64_t i = 0; i < values->length; i++) { int32_t value; memcpy(&value, values->data + i * 4, 4); if (value < 0 || value > 255) { memset(bytes->data + i, 0, (size_t)(values->length - i)); xenith_raise("a byte must be from 0 to 255", "XEN300", "Bytes Error"); return; } bytes->data[i] = (unsigned char)value; }
}
void xenith_host_bytes_index_of(void *raw, void *raw_part, int64_t start, int64_t *out) { XenithList *bytes = raw, *part = raw_part; out[0] = xenith_index_of(bytes->data, bytes->length, part->data, part->length, start); }
void xenith_host_bytes_slice(void *raw, int64_t start, int64_t end, int64_t *out) { XenithList *bytes = raw; int fits = xenith_range_fits(start, end, bytes->length); out[0] = (int64_t)(intptr_t)(fits ? xenith_bytes_new(bytes->data + start, end - start) : (void *)&xenith_error_list); }
// Up to `length` bytes from a place in a file. Fewer if it ends before that.
void xenith_host_fs_read_part(const unsigned char *path, int64_t path_length, int64_t start, int64_t length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list; out[1] = (int64_t)(intptr_t)xenith_empty_text; out[2] = 0;
    char *name = xenith_fs_path(path, path_length); if (!name) return;
    const char *problem = start < 0 || length < 0 || length > INT32_MAX ? "the part of the file is invalid" : NULL;
    int fd = problem ? -1 : open(name, O_RDONLY | O_CLOEXEC); free(name);
    if (!problem && fd < 0) problem = "unable to open file";
    XenithList *data = NULL; int64_t used = 0;
    if (!problem) {
        // Not more memory than the file has bytes, where that is known.
        struct stat info; if (!fstat(fd, &info) && S_ISREG(info.st_mode)) { int64_t left = (int64_t)info.st_size - start; if (left < 0) left = 0; if (length > left) length = left; }
        data = xenith_list_new(length, 1); if (xenith_error_pending()) { close(fd); return; }
        while (used < length) {
            ssize_t count = pread(fd, data->data + used, (size_t)(length - used), (off_t)(start + used));
            if (count < 0 && errno == EINTR) continue;
            if (count < 0) problem = "unable to read file";
            if (count <= 0) break;
            used += count;
        }
        data->length = used;
    }
    if (fd >= 0) close(fd);
    out[0] = (int64_t)(intptr_t)(data ? data : xenith_list_new(0, 1));
    if (problem) xenith_host_text(out + 1, problem, (int64_t)strlen(problem));
}
// When a file last changed, in milliseconds since 1970.
void xenith_host_fs_modified(const unsigned char *path, int64_t length, int64_t *out) {
    out[0] = 0; out[1] = (int64_t)(intptr_t)xenith_empty_text; out[2] = 0;
    char *name = xenith_fs_path(path, length); if (!name) return;
    struct stat info; int failed = stat(name, &info); free(name);
    if (failed) { xenith_host_text(out + 1, "unable to stat path", 19); return; }
#if defined(__APPLE__)
    struct timespec changed = info.st_mtimespec;
#else
    struct timespec changed = info.st_mtim;
#endif
    out[0] = (int64_t)changed.tv_sec * 1000 + changed.tv_nsec / 1000000;
}
void xenith_host_fs_rename(const unsigned char *from, int64_t from_length, const unsigned char *to, int64_t to_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    char *old = xenith_fs_path(from, from_length); if (!old) return;
    char *new = xenith_fs_path(to, to_length); if (!new) { free(old); return; }
    if (rename(old, new) != 0) xenith_host_text(out, "unable to rename path", 21);
    free(old); free(new);
}
// deserialize<T>: one strict pass over the text makes an index of its values, as bytes that
// the program owns, and the decoders that check.rs writes read values through that. The
// children of a value are after it, and `next` skips all of them. In an object, each key is
// a string and its value is the node after it.
typedef struct { uint32_t start, end, next, kind; } XenithJsonNode;
#define XENITH_JSON_DEPTH 128
static void xenith_json_raise(const char *message) { xenith_raise(message, "XEN-JSON", "JSON Error"); }
static int xenith_json_digits(const unsigned char *text, int64_t length, int64_t *at) { int64_t start = *at; while (*at < length && text[*at] >= '0' && text[*at] <= '9') (*at)++; return *at > start; }
static int xenith_json_number(const unsigned char *text, int64_t length, int64_t *at) {
    if (*at < length && text[*at] == '-') (*at)++;
    if (*at < length && text[*at] == '0') (*at)++;
    else if (!xenith_json_digits(text, length, at)) return 0;
    if (*at < length && text[*at] == '.') { (*at)++; if (!xenith_json_digits(text, length, at)) return 0; }
    if (*at < length && (text[*at] == 'e' || text[*at] == 'E')) {
        (*at)++;
        if (*at < length && (text[*at] == '+' || text[*at] == '-')) (*at)++;
        if (!xenith_json_digits(text, length, at)) return 0;
    }
    return 1;
}
static int xenith_json_word(const unsigned char *text, int64_t length, int64_t *at, const char *word) { int64_t size = (int64_t)strlen(word); if (length - *at < size || memcmp(text + *at, word, (size_t)size)) return 0; *at += size; return 1; }
void xenith_host_json_index(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    if (length > UINT32_MAX - 1) { xenith_json_raise("the JSON is too long"); return; }
    enum { VALUE, ITEM, FIELD, KEY, AFTER } state = VALUE;
    uint32_t open[XENITH_JSON_DEPTH];
    int depth = 0;
    int64_t at = 0, count = 0, capacity = length / 8 + 8;
    XenithJsonNode *nodes = malloc((size_t)capacity * sizeof(*nodes));
    if (!nodes) { xenith_allocation_failure(); return; }
    for (;;) {
        xenith_json_ws(text, length, &at);
        if (at >= length) { if (state == AFTER && !depth) break; goto invalid; }
        unsigned char c = text[at];
        int object = depth && nodes[open[depth - 1]].kind == '{';
        if ((c == '}' && object && (state == FIELD || state == AFTER)) || (c == ']' && depth && !object && (state == ITEM || state == AFTER))) {
            XenithJsonNode *node = nodes + open[--depth];
            node->end = (uint32_t)++at; node->next = (uint32_t)count; state = AFTER;
            continue;
        }
        if (state == AFTER) {
            if (!depth || c != ',') goto invalid;
            at++; state = object ? KEY : VALUE;
            continue;
        }
        if (count == capacity) {
            XenithJsonNode *more = realloc(nodes, (size_t)(capacity * 2) * sizeof(*nodes));
            if (!more) { free(nodes); xenith_allocation_failure(); return; }
            nodes = more; capacity *= 2;
        }
        XenithJsonNode *node = nodes + count++;
        node->start = (uint32_t)at; node->next = (uint32_t)count; node->kind = c;
        if (state == FIELD || state == KEY) {
            if (c != '"' || !xenith_json_string_token(text, length, &at)) goto invalid;
            node->end = (uint32_t)at;
            xenith_json_ws(text, length, &at);
            if (at >= length || text[at] != ':') goto invalid;
            at++; state = VALUE;
            continue;
        }
        if (c == '{' || c == '[') {
            if (depth == XENITH_JSON_DEPTH) { free(nodes); xenith_json_raise("the JSON is nested more than 128 deep"); return; }
            open[depth++] = (uint32_t)(count - 1);
            at++; state = c == '{' ? FIELD : ITEM;
            continue;
        }
        if (c == '"') { if (!xenith_json_string_token(text, length, &at)) goto invalid; }
        else if (c == 't') { if (!xenith_json_word(text, length, &at, "true")) goto invalid; }
        else if (c == 'f') { if (!xenith_json_word(text, length, &at, "false")) goto invalid; }
        else if (c == 'n') { if (!xenith_json_word(text, length, &at, "null")) goto invalid; }
        else { node->kind = '0'; if (!xenith_json_number(text, length, &at)) goto invalid; }
        node->end = (uint32_t)at; state = AFTER;
    }
    out[0] = (int64_t)(intptr_t)xenith_bytes_new((const unsigned char *)nodes, count * (int64_t)sizeof(*nodes));
    free(nodes);
    return;
invalid:
    free(nodes);
    if (at >= length) { xenith_json_raise("not valid JSON: it ends too early"); return; }
    {
        char message[96]; int64_t line = 1, column = 1;
        for (int64_t i = 0; i < at; i++) { if (text[i] == '\n') { line++; column = 1; } else if ((text[i] & 0xc0) != 0x80) column++; }
        snprintf(message, sizeof(message), "not valid JSON at line %lld, column %lld", (long long)line, (long long)column);
        xenith_json_raise(message);
    }
}
// fields_decode<T>: the same readers for the fields of a form, where every value is text. The
// text is an object with a list of strings for each field. Its lists become nodes of kind 'F'
// and their strings 'S', and for those the readers make numbers and more from text.
void xenith_host_fields_index(const unsigned char *text, int64_t length, int64_t *out) {
    xenith_host_json_index(text, length, out); if (xenith_error_pending()) return;
    XenithList *index = (XenithList *)(intptr_t)out[0]; XenithJsonNode *nodes = (XenithJsonNode *)index->data;
    for (uint32_t key = 1; key < nodes[0].next; key = nodes[key + 1].next) {
        nodes[key + 1].kind = 'F';
        for (uint32_t item = key + 2; item < nodes[key + 1].next; item++) nodes[item].kind = 'S';
    }
}
static const XenithJsonNode *xenith_json_node(void *raw, int64_t at) { return (const XenithJsonNode *)((XenithList *)raw)->data + at; }
// Adds a part of a path if it fits, and reports whether it did.
static int xenith_json_path_add(char *path, size_t size, size_t *used, const char *before, const char *part, size_t length, const char *after) {
    size_t add = strlen(before) + length + strlen(after);
    if (*used + add + 4 > size) { memcpy(path + *used, "...", 4); *used += 3; return 0; }
    *used += (size_t)snprintf(path + *used, size - *used, "%s%.*s%s", before, (int)length, part, after);
    return 1;
}
// Where a node is, as in `users[2].name`: down from the root, to the child that has it.
static size_t xenith_json_path(const unsigned char *text, void *raw, int64_t target, char *path, size_t size) {
    size_t used = 0; int64_t at = 0; path[0] = 0;
    while (at != target) {
        const XenithJsonNode *parent = xenith_json_node(raw, at);
        int object = parent->kind == '{'; int64_t child = at + 1, position = 0;
        while (child < parent->next) {
            int64_t value = object ? child + 1 : child;
            if (target < xenith_json_node(raw, value)->next) {
                const XenithJsonNode *key = xenith_json_node(raw, child); char number[24]; int fits;
                if (object) fits = xenith_json_path_add(path, size, &used, used ? "." : "", (const char *)text + key->start + 1, key->end - key->start - 2, "");
                else { snprintf(number, sizeof(number), "%lld", (long long)position); fits = xenith_json_path_add(path, size, &used, "[", number, strlen(number), "]"); }
                if (!fits || target == child) return used;
                at = value;
                break;
            }
            child = xenith_json_node(raw, value)->next; position++;
        }
        if (child >= parent->next) break;
    }
    return used;
}
static void xenith_json_problem(const unsigned char *text, void *raw, int64_t at, const char *problem) {
    char path[200], message[720];
    size_t used = xenith_json_path(text, raw, at, path, sizeof(path));
    snprintf(message, sizeof(message), "%s%s%s", path, used ? ": " : "", problem);
    xenith_json_raise(message);
}
// The first text of a field, or the text itself in a list. NULL for a value of JSON.
static const XenithJsonNode *xenith_field_node(void *raw, int64_t at) { const XenithJsonNode *node = xenith_json_node(raw, at); return node->kind == 'F' ? node + 1 : node->kind == 'S' ? node : NULL; }
// What a field has, without quotes and without spaces around it. Escapes stay, since nothing
// that a number or a bool can be has one.
static const unsigned char *xenith_field_text(const unsigned char *text, const XenithJsonNode *node, int64_t *length) {
    int64_t start = node->start + 1, end = (int64_t)node->end - 1;
    while (start < end && text[start] == ' ') start++;
    while (end > start && text[end - 1] == ' ') end--;
    *length = end - start; return text + start;
}
static void xenith_json_expected(const unsigned char *text, void *raw, int64_t at, const char *expected) {
    uint32_t kind = xenith_json_node(raw, at)->kind; char problem[160];
    const XenithJsonNode *field = xenith_field_node(raw, at);
    if (field) {
        int64_t size = (int64_t)field->end - field->start - 2, shown = size > 60 ? 60 : size; const char *value = (const char *)text + field->start + 1;
        while (shown < size && shown && ((unsigned char)value[shown] & 0xc0) == 0x80) shown--;
        if (size) snprintf(problem, sizeof(problem), "expected %s, found \"%.*s%s\"", expected, (int)shown, value, shown < size ? "..." : "");
        else snprintf(problem, sizeof(problem), "expected %s, found nothing", expected);
        xenith_json_problem(text, raw, at, problem);
        return;
    }
    const char *found = kind == '{' ? "an object" : kind == '[' ? "a list" : kind == '"' ? "a string" : kind == '0' ? "a number" : kind == 'n' ? "null" : kind == 't' ? "true" : "false";
    snprintf(problem, sizeof(problem), "expected %s, found %s", expected, found);
    xenith_json_problem(text, raw, at, problem);
}
void xenith_host_json_text(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) {
    (void)length; out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    const XenithJsonNode *field = xenith_field_node(raw, at), *node = field ? field : xenith_json_node(raw, at);
    if (!field && node->kind != '"') { xenith_json_expected(text, raw, at, "a string"); return; }
    unsigned char *value = xenith_empty_text, *error = xenith_empty_text; int64_t value_length = 0, error_length = 0;
    int64_t size = (int64_t)node->end - node->start;
    if (!memchr(text + node->start, '\\', (size_t)size)) xenith_text(text + node->start + 1, size - 2, &value, &value_length);
    else xenith_json_string(text + node->start, size, &value, &value_length, &error, &error_length);
    if (error_length) { char problem[160]; snprintf(problem, sizeof(problem), "%.*s", (int)error_length, (const char *)error); xenith_release(error); xenith_json_problem(text, raw, at, problem); return; }
    out[0] = (int64_t)(intptr_t)value; out[1] = value_length;
}
static int64_t xenith_json_whole(const unsigned char *text, void *raw, int64_t at, int64_t least, int64_t most, const char *name) {
    const XenithJsonNode *node = xenith_json_node(raw, at), *field = xenith_field_node(raw, at); char problem[64];
    int64_t i = node->start, end = node->end, value = 0;
    if (field) {
        i = xenith_field_text(text, field, &end) - text; end += i;
        int64_t digits = i + (i < end && text[i] == '-'); if (!xenith_json_digits(text, end, &digits) || digits != end) { xenith_json_expected(text, raw, at, "a whole number"); return 0; }
    } else if (node->kind != '0') { xenith_json_expected(text, raw, at, "a whole number"); return 0; }
    int negative = text[i] == '-'; if (negative) i++;
    for (; i < end; i++) {
        if (text[i] < '0' || text[i] > '9') { xenith_json_problem(text, raw, at, "expected a whole number"); return 0; }
        int digit = text[i] - '0';
        if (__builtin_mul_overflow(value, 10, &value) || __builtin_sub_overflow(value, digit, &value)) goto outside;
    }
    if (!negative) { if (value == INT64_MIN) goto outside; value = -value; }
    if (value >= least && value <= most) return value;
outside:
    snprintf(problem, sizeof(problem), "the number doesn't fit in an %s", name);
    xenith_json_problem(text, raw, at, problem);
    return 0;
}
void xenith_host_json_i32(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) { (void)length; out[0] = xenith_json_whole(text, raw, at, INT32_MIN, INT32_MAX, "i32"); }
void xenith_host_json_i64(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) { (void)length; out[0] = xenith_json_whole(text, raw, at, INT64_MIN, INT64_MAX, "i64"); }
// A whole number of up to 128 bits. The smaller types that an i64 doesn't cover are read as one and then narrowed.
static void xenith_json_wide(const unsigned char *text, void *raw, int64_t at, int is_unsigned, int64_t *out) {
    out[0] = out[1] = 0;
    const XenithJsonNode *node = xenith_json_node(raw, at), *field = xenith_field_node(raw, at);
    int64_t i = node->start, end = node->end;
    if (field) {
        i = xenith_field_text(text, field, &end) - text; end += i;
        int64_t digits = i + (i < end && text[i] == '-'); if (!xenith_json_digits(text, end, &digits) || digits != end) { xenith_json_expected(text, raw, at, "a whole number"); return; }
    } else if (node->kind != '0') { xenith_json_expected(text, raw, at, "a whole number"); return; }
    int negative = text[i] == '-'; if (negative) i++;
    xenith_u128 value = 0, most = is_unsigned ? ~(xenith_u128)0 : ((xenith_u128)1 << 127) - !negative;
    for (; i < end; i++) {
        if (text[i] < '0' || text[i] > '9') { xenith_json_problem(text, raw, at, "expected a whole number"); return; }
        xenith_u128 digit = (xenith_u128)(text[i] - '0');
        if (value > (most - digit) / 10) goto outside;
        value = value * 10 + digit;
    }
    if (negative && is_unsigned && value) goto outside;
    xenith_wide_out(negative ? 0 - value : value, (uint64_t *)out);
    return;
outside:
    xenith_json_problem(text, raw, at, is_unsigned ? "the number doesn't fit in a u128" : "the number doesn't fit in an i128");
}
void xenith_host_json_i128(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) { (void)length; xenith_json_wide(text, raw, at, 0, out); }
void xenith_host_json_u128(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) { (void)length; xenith_json_wide(text, raw, at, 1, out); }
void xenith_host_json_float(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) {
    (void)length; out[0] = 0;
    const XenithJsonNode *node = xenith_json_node(raw, at), *field = xenith_field_node(raw, at);
    const unsigned char *number = text + node->start; int64_t length_of_field = 0, checked = 0;
    if (field) {
        // Browsers also send `.5`, which JSON doesn't have.
        number = xenith_field_text(text, field, &length_of_field); checked = length_of_field && number[0] == '-';
        int whole = xenith_json_digits(number, length_of_field, &checked), fits = whole;
        if (checked < length_of_field && number[checked] == '.') { checked++; fits = xenith_json_digits(number, length_of_field, &checked); }
        if (fits && checked < length_of_field && (number[checked] == 'e' || number[checked] == 'E')) { checked++; if (checked < length_of_field && (number[checked] == '+' || number[checked] == '-')) checked++; fits = xenith_json_digits(number, length_of_field, &checked); }
        if (!fits || checked != length_of_field) { xenith_json_expected(text, raw, at, "a number"); return; }
    } else if (node->kind != '0') { xenith_json_expected(text, raw, at, "a number"); return; }
    size_t size = field ? (size_t)length_of_field : node->end - node->start; char small[64]; char *buffer = size < sizeof(small) ? small : malloc(size + 1);
    if (!buffer) { xenith_allocation_failure(); return; }
    memcpy(buffer, number, size); buffer[size] = 0;
    double value = strtod(buffer, NULL);
    if (buffer != small) free(buffer);
    if (!isfinite(value)) { xenith_json_problem(text, raw, at, "the number doesn't fit in an f64"); return; }
    memcpy(out, &value, 8);
}
void xenith_host_json_bool(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) {
    (void)length; uint32_t kind = xenith_json_node(raw, at)->kind; const XenithJsonNode *field = xenith_field_node(raw, at);
    if (field) {
        // A box that is ticked is `on`. One that isn't is left out by browsers.
        static const char *const words[] = {"on", "true", "1", "off", "false", "0", ""}; int64_t size; const unsigned char *word = xenith_field_text(text, field, &size);
        for (int i = 0; i < 7; i++) if ((int64_t)strlen(words[i]) == size && !memcmp(words[i], word, (size_t)size)) { out[0] = i < 3; return; }
        out[0] = 0; xenith_json_expected(text, raw, at, "true or false"); return;
    }
    out[0] = kind == 't'; if (kind != 't' && kind != 'f') xenith_json_expected(text, raw, at, "true or false");
}
void xenith_host_json_null(const unsigned char *text, int64_t length, void *raw, int64_t at) { (void)length; if (xenith_json_node(raw, at)->kind != 'n') xenith_json_expected(text, raw, at, "null"); }
void xenith_host_json_is_null(void *raw, int64_t at, int64_t *out) { const XenithJsonNode *field = xenith_field_node(raw, at); out[0] = field ? field->end - field->start == 2 : xenith_json_node(raw, at)->kind == 'n'; }
void xenith_host_json_next(void *raw, int64_t at, int64_t *out) { out[0] = xenith_json_node(raw, at)->next; }
// Both give the place after the last child. `count` is how many values there have to be, or -1.
void xenith_host_json_list(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t count, int64_t *out) {
    (void)length; const XenithJsonNode *node = xenith_json_node(raw, at); out[0] = node->next;
    if (node->kind != '[' && node->kind != 'F') { xenith_json_expected(text, raw, at, "a list"); return; }
    if (count < 0) return;
    int64_t found = 0; char problem[96];
    for (int64_t item = at + 1; item < node->next; item = xenith_json_node(raw, item)->next) found++;
    if (found != count) { snprintf(problem, sizeof(problem), "expected a list of %lld, found %lld", (long long)count, (long long)found); xenith_json_problem(text, raw, at, problem); }
}
void xenith_host_json_object(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) { (void)length; const XenithJsonNode *node = xenith_json_node(raw, at); out[0] = node->next; if (node->kind != '{') xenith_json_expected(text, raw, at, "an object"); }
// The value of a field, or -1. If the object has the name more than once, the last one counts.
void xenith_host_json_field(const unsigned char *text, int64_t length, void *raw, int64_t at, const unsigned char *name, int64_t name_length, int64_t needed, int64_t *out) {
    (void)length; out[0] = -1; int64_t end = xenith_json_node(raw, at)->next;
    for (int64_t key = at + 1; key < end; key = xenith_json_node(raw, key + 1)->next) {
        const XenithJsonNode *node = xenith_json_node(raw, key); const unsigned char *start = text + node->start;
        int64_t size = (int64_t)node->end - node->start;
        // Most keys are another one of the same length, or are longer and have no escapes.
        int same = size - 2 == name_length && (!name_length || start[1] == name[0]) && !memcmp(start + 1, name, (size_t)name_length);
        if (same || (size - 2 > name_length && xenith_json_plain_until(text, node->end, node->start + 1) != node->end - 1 && xenith_json_key_matches(text, node->start, node->end, name, name_length))) out[0] = node[1].kind == 'F' && node[1].next == key + 2 ? -1 : key + 1;
    }
    if (out[0] >= 0 || !needed) return;
    char path[200], message[512]; size_t used = xenith_json_path(text, raw, at, path, sizeof(path));
    snprintf(message, sizeof(message), "%s%s%.*s is missing", path, used ? "." : "", name_length > 200 ? 200 : (int)name_length, (const char *)name);
    xenith_json_raise(message);
}
// The name of an enum's variant: the string itself, or the only key of an object.
void xenith_host_json_variant(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    const XenithJsonNode *node = xenith_json_node(raw, at);
    if (node->kind == '"' || xenith_field_node(raw, at)) { xenith_host_json_text(text, length, raw, at, out); return; }
    if (node->kind != '{') { xenith_json_expected(text, raw, at, "a string or an object"); return; }
    if (node->next == at + 1 || xenith_json_node(raw, at + 2)->next != node->next) { xenith_json_problem(text, raw, at, "expected an object with one field"); return; }
    xenith_host_json_text(text, length, raw, at + 1, out);
}
void xenith_host_json_payload(void *raw, int64_t at, int64_t *out) { out[0] = xenith_json_node(raw, at)->kind == '{' ? at + 2 : -1; }
// What a type that is a text in JSON reads itself from: a string, or a number as it is written.
void xenith_host_json_word(const unsigned char *text, int64_t length, void *raw, int64_t at, int64_t *out) {
    const XenithJsonNode *node = xenith_json_node(raw, at);
    if (node->kind == '0' && !xenith_field_node(raw, at)) { xenith_host_text(out, text + node->start, (int64_t)node->end - node->start); return; }
    xenith_host_json_text(text, length, raw, at, out);
}
void xenith_host_json_misfit(const unsigned char *text, int64_t length, void *raw, int64_t at, const unsigned char *name, int64_t name_length) {
    (void)length; char problem[128];
    snprintf(problem, sizeof(problem), "expected a %.*s", name_length > 80 ? 80 : (int)name_length, (const char *)name);
    xenith_json_problem(text, raw, at, problem);
}
// A whole number that the type of its place doesn't hold. `name` is the type with its article, as in "a u8".
void xenith_host_json_outside(const unsigned char *text, int64_t length, void *raw, int64_t at, const unsigned char *name, int64_t name_length) {
    (void)length; char problem[128];
    snprintf(problem, sizeof(problem), "the number doesn't fit in %.*s", name_length > 80 ? 80 : (int)name_length, (const char *)name);
    xenith_json_problem(text, raw, at, problem);
}
void xenith_host_json_unknown(const unsigned char *text, int64_t length, void *raw, int64_t at, const unsigned char *names, int64_t names_length) {
    (void)length; char problem[400]; int cut = names_length > 300;
    snprintf(problem, sizeof(problem), "expected one of %.*s%s", cut ? 300 : (int)names_length, (const char *)names, cut ? "..." : "");
    xenith_json_problem(text, raw, at, problem);
}
int8_t xenith_list_contains_i64(void *raw, int64_t needle) { XenithList *list = raw; for (int64_t i = 0; i < list->length; i++) { int64_t value = 0; memcpy(&value, list->data + i * list->width, 8); if (value == needle) return 1; } return 0; }
"#
);

pub fn write_source(directory: &Path) -> std::io::Result<PathBuf> {
    let path = directory.join("xenith-runtime.c");
    fs::write(&path, SOURCE)?;
    Ok(path)
}

/// Flags the host C compiler needs to build the runtime and link a program
/// against it. Every caller that compiles the runtime goes through this, so the
/// platform differences live in one place.
/// The runtime, compiled with optimisations. That takes about a second, so the result
/// is kept in the user's cache folder and shared by every project. `directory` is
/// used instead if there is no such folder.
pub fn compiled(directory: &Path) -> Result<PathBuf, NativeError> {
    let mut hasher = DefaultHasher::new();
    SOURCE.hash(&mut hasher);
    COMPILE_ARGS.hash(&mut hasher);
    for variable in ["SDKROOT", "MACOSX_DEPLOYMENT_TARGET"] {
        std::env::var_os(variable).hash(&mut hasher);
    }
    let name = format!("runtime-{}-{:016x}", std::env::consts::ARCH, hasher.finish());
    let cache = cache_directory().filter(|cache| fs::create_dir_all(cache).is_ok());
    let cache = cache.as_deref().unwrap_or(directory);
    let object = cache.join(format!("{name}.o"));
    if object.is_file() {
        return Ok(object);
    }

    // Builds may run at the same time, so each prepares its own file and moves it
    // into place when it's complete.
    static ATTEMPT: AtomicUsize = AtomicUsize::new(0);
    let attempt = ATTEMPT.fetch_add(1, Ordering::Relaxed);
    let own = cache.join(format!("{name}-{}-{attempt}", std::process::id()));
    fs::create_dir_all(&own).map_err(NativeError::io)?;
    let compile = || {
        let source = write_source(&own).map_err(NativeError::io)?;
        let unfinished = own.join("runtime.o");
        let output = Command::new("cc")
            .args(COMPILE_ARGS)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&unfinished)
            .output()
            .map_err(super::codegen::compiler_error)?;
        if !output.status.success() {
            return Err(NativeError::toolchain(format!(
                "the C compiler could not compile the runtime\n{}",
                String::from_utf8_lossy(&output.stderr).trim_end()
            )));
        }
        fs::rename(unfinished, &object).map_err(NativeError::io)
    };
    let compiled = compile();
    let _ = fs::remove_dir_all(&own);
    compiled.map(|()| object)
}

// Position-independent, so that it can be part of a library.
const COMPILE_ARGS: &[&str] = &["-O2", "-w", "-fPIC"];

fn cache_directory() -> Option<PathBuf> {
    let folder = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(cache) = folder("XENITH_CACHE_DIR") {
        return Some(cache.into());
    }
    if let Some(cache) = folder("XDG_CACHE_HOME") {
        return Some(PathBuf::from(cache).join("xenith"));
    }
    let caches = if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    };
    Some(PathBuf::from(folder("HOME")?).join(caches).join("xenith"))
}

pub fn host_link_args() -> Vec<String> {
    let mut args = vec!["-pthread".to_string()];
    // SQLite is weakly referenced by the runtime, so prevent Linux linkers
    // using --as-needed from dropping the library.
    if cfg!(target_os = "linux") {
        args.push("-Wl,--no-as-needed".into());
        // Before glibc 2.34, `dlopen` was in a library of its own.
        args.push("-ldl".into());
    }
    args.push("-lsqlite3".into());
    args
}
