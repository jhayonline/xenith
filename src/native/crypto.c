// Hashes and passwords for std::crypto, and base64 for std::bytes.

typedef struct { uint32_t state[8]; uint64_t length; unsigned char block[64]; size_t used; } XenithSha256;
static const uint32_t xenith_sha256_start[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
static const uint32_t xenith_sha256_round[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};
static uint32_t xenith_rotate_right(uint32_t value, int by) { return value >> by | value << (32 - by); }
static void xenith_sha256_block(uint32_t *state, const unsigned char *block) {
    uint32_t w[64], v[8];
    for (int i = 0; i < 16; i++) w[i] = (uint32_t)block[i * 4] << 24 | (uint32_t)block[i * 4 + 1] << 16 | (uint32_t)block[i * 4 + 2] << 8 | block[i * 4 + 3];
    for (int i = 16; i < 64; i++) {
        uint32_t a = xenith_rotate_right(w[i - 15], 7) ^ xenith_rotate_right(w[i - 15], 18) ^ w[i - 15] >> 3;
        uint32_t b = xenith_rotate_right(w[i - 2], 17) ^ xenith_rotate_right(w[i - 2], 19) ^ w[i - 2] >> 10;
        w[i] = w[i - 16] + a + w[i - 7] + b;
    }
    memcpy(v, state, sizeof(v));
    for (int i = 0; i < 64; i++) {
        uint32_t one = v[7] + (xenith_rotate_right(v[4], 6) ^ xenith_rotate_right(v[4], 11) ^ xenith_rotate_right(v[4], 25)) + ((v[4] & v[5]) ^ (~v[4] & v[6])) + xenith_sha256_round[i] + w[i];
        uint32_t two = (xenith_rotate_right(v[0], 2) ^ xenith_rotate_right(v[0], 13) ^ xenith_rotate_right(v[0], 22)) + ((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
        v[7] = v[6]; v[6] = v[5]; v[5] = v[4]; v[4] = v[3] + one; v[3] = v[2]; v[2] = v[1]; v[1] = v[0]; v[0] = one + two;
    }
    for (int i = 0; i < 8; i++) state[i] += v[i];
}
static void xenith_sha256_begin(XenithSha256 *hash) { memcpy(hash->state, xenith_sha256_start, sizeof(hash->state)); hash->length = 0; hash->used = 0; }
static void xenith_sha256_add(XenithSha256 *hash, const unsigned char *data, size_t length) {
    hash->length += length;
    if (hash->used) {
        size_t part = 64 - hash->used < length ? 64 - hash->used : length;
        memcpy(hash->block + hash->used, data, part); hash->used += part; data += part; length -= part;
        if (hash->used < 64) return;
        xenith_sha256_block(hash->state, hash->block); hash->used = 0;
    }
    for (; length >= 64; data += 64, length -= 64) xenith_sha256_block(hash->state, data);
    if (length) memcpy(hash->block, data, length);
    hash->used = length;
}
static void xenith_sha256_end(XenithSha256 *hash, unsigned char *out) {
    uint64_t bits = hash->length * 8;
    hash->block[hash->used++] = 0x80;
    if (hash->used > 56) { memset(hash->block + hash->used, 0, 64 - hash->used); xenith_sha256_block(hash->state, hash->block); hash->used = 0; }
    memset(hash->block + hash->used, 0, 56 - hash->used);
    for (int i = 0; i < 8; i++) hash->block[56 + i] = (unsigned char)(bits >> (56 - i * 8));
    xenith_sha256_block(hash->state, hash->block);
    for (int i = 0; i < 32; i++) out[i] = (unsigned char)(hash->state[i / 4] >> (24 - i % 4 * 8));
}

typedef struct { XenithSha256 inner, outer; } XenithHmac;
static void xenith_hmac_begin(XenithHmac *hmac, const unsigned char *key, size_t length) {
    unsigned char block[64] = {0}, pad[64];
    if (length > 64) { xenith_sha256_begin(&hmac->inner); xenith_sha256_add(&hmac->inner, key, length); xenith_sha256_end(&hmac->inner, block); }
    else if (length) memcpy(block, key, length);
    for (int i = 0; i < 64; i++) pad[i] = block[i] ^ 0x36;
    xenith_sha256_begin(&hmac->inner); xenith_sha256_add(&hmac->inner, pad, 64);
    for (int i = 0; i < 64; i++) pad[i] = block[i] ^ 0x5c;
    xenith_sha256_begin(&hmac->outer); xenith_sha256_add(&hmac->outer, pad, 64);
}
static void xenith_hmac_end(XenithHmac *hmac, unsigned char *out) { xenith_sha256_end(&hmac->inner, out); xenith_sha256_add(&hmac->outer, out, 32); xenith_sha256_end(&hmac->outer, out); }

// PBKDF2 with one iteration, which is all that scrypt needs.
static void xenith_pbkdf2(const XenithHmac *password, const unsigned char *salt, size_t salt_length, unsigned char *out, size_t length) {
    XenithHmac salted = *password; xenith_sha256_add(&salted.inner, salt, salt_length);
    for (uint32_t i = 1; length; i++) {
        XenithHmac hmac = salted; unsigned char number[4] = {(unsigned char)(i >> 24), (unsigned char)(i >> 16), (unsigned char)(i >> 8), (unsigned char)i}, part[32];
        xenith_sha256_add(&hmac.inner, number, 4); xenith_hmac_end(&hmac, part);
        size_t size = length < 32 ? length : 32; memcpy(out, part, size); out += size; length -= size;
    }
}
static uint32_t xenith_rotate_left(uint32_t value, int by) { return value << by | value >> (32 - by); }
static void xenith_salsa(uint32_t *b) {
    uint32_t x[16]; memcpy(x, b, sizeof(x));
#define XENITH_QUARTER(a, b, c, d) x[b] ^= xenith_rotate_left(x[a] + x[d], 7); x[c] ^= xenith_rotate_left(x[b] + x[a], 9); x[d] ^= xenith_rotate_left(x[c] + x[b], 13); x[a] ^= xenith_rotate_left(x[d] + x[c], 18);
    for (int i = 0; i < 4; i++) {
        XENITH_QUARTER(0, 4, 8, 12) XENITH_QUARTER(5, 9, 13, 1) XENITH_QUARTER(10, 14, 2, 6) XENITH_QUARTER(15, 3, 7, 11)
        XENITH_QUARTER(0, 1, 2, 3) XENITH_QUARTER(5, 6, 7, 4) XENITH_QUARTER(10, 11, 8, 9) XENITH_QUARTER(15, 12, 13, 14)
    }
#undef XENITH_QUARTER
    for (int i = 0; i < 16; i++) b[i] += x[i];
}
// `from` and `to` are 2r blocks of 16 words.
static void xenith_scrypt_mix(const uint32_t *from, uint32_t *to, size_t r) {
    uint32_t x[16]; memcpy(x, from + (2 * r - 1) * 16, 64);
    for (size_t i = 0; i < 2 * r; i++) {
        for (int j = 0; j < 16; j++) x[j] ^= from[i * 16 + j];
        xenith_salsa(x);
        memcpy(to + (i / 2 + (i & 1) * r) * 16, x, 64);
    }
}
// RFC 7914. 0 if there is no memory for it. Runs on a helper thread, so it doesn't use the runtime.
static int xenith_scrypt(const unsigned char *password, size_t password_length, const unsigned char *salt, size_t salt_length, int log_n, size_t r, size_t p, unsigned char *out, size_t length) {
    size_t n = (size_t)1 << log_n, size = 128 * r, words = 32 * r;
    unsigned char *blocks = malloc(size * p); uint32_t *x = malloc(size * 2);
    // Not from `malloc`, which may keep the 32 MB of each hash for later.
    void *memory_or_none = mmap(NULL, size * n, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    uint32_t *memory = memory_or_none == MAP_FAILED ? NULL : memory_or_none;
    int fits = blocks && memory && x;
    if (fits) {
        uint32_t *y = x + words; XenithHmac hmac; xenith_hmac_begin(&hmac, password, password_length);
        xenith_pbkdf2(&hmac, salt, salt_length, blocks, size * p);
        for (size_t part = 0; part < p; part++) {
            unsigned char *block = blocks + part * size;
            for (size_t i = 0; i < words; i++) x[i] = block[i * 4] | (uint32_t)block[i * 4 + 1] << 8 | (uint32_t)block[i * 4 + 2] << 16 | (uint32_t)block[i * 4 + 3] << 24;
            for (size_t i = 0; i < n; i++) { memcpy(memory + i * words, x, size); xenith_scrypt_mix(memory + i * words, x, r); }
            for (size_t i = 0; i < n; i++) {
                const uint32_t *other = memory + (x[words - 16] & (n - 1)) * words;
                for (size_t j = 0; j < words; j++) x[j] ^= other[j];
                xenith_scrypt_mix(x, y, r);
                // `n` is even, so `x` ends where it began.
                uint32_t *swap = x; x = y; y = swap;
            }
            for (size_t i = 0; i < words; i++) for (int j = 0; j < 4; j++) block[i * 4 + j] = (unsigned char)(x[i] >> j * 8);
        }
        xenith_pbkdf2(&hmac, blocks, size * p, out, length);
    }
    free(blocks); free(x); if (memory) munmap(memory, size * n);
    return fits;
}

// SHA-1 is broken for signatures. Old protocols, such as WebSocket, still ask for it.
void xenith_host_crypto_sha1(void *raw, int64_t *out) {
    XenithList *data = raw; uint32_t state[5] = {0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0};
    int64_t length = data->length, blocks = (length + 8) / 64 + 1; unsigned char result[20];
    for (int64_t at = 0; at < blocks; at++) {
        unsigned char block[64]; int64_t start = at * 64, left = length - start; uint32_t w[80], v[5];
        if (left >= 64) memcpy(block, data->data + start, 64);
        else {
            memset(block, 0, 64); if (left > 0) memcpy(block, data->data + start, (size_t)left);
            if (left >= 0) block[left] = 0x80;
            if (at == blocks - 1) for (int i = 0; i < 8; i++) block[56 + i] = (unsigned char)((uint64_t)length * 8 >> (56 - i * 8));
        }
        for (int i = 0; i < 16; i++) w[i] = (uint32_t)block[i * 4] << 24 | (uint32_t)block[i * 4 + 1] << 16 | (uint32_t)block[i * 4 + 2] << 8 | block[i * 4 + 3];
        for (int i = 16; i < 80; i++) w[i] = xenith_rotate_left(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1);
        memcpy(v, state, sizeof(v));
        for (int i = 0; i < 80; i++) {
            uint32_t mixed = i < 20 ? ((v[1] & v[2]) | (~v[1] & v[3])) + 0x5a827999 : i < 40 ? (v[1] ^ v[2] ^ v[3]) + 0x6ed9eba1 : i < 60 ? ((v[1] & v[2]) | (v[1] & v[3]) | (v[2] & v[3])) + 0x8f1bbcdc : (v[1] ^ v[2] ^ v[3]) + 0xca62c1d6;
            uint32_t next = xenith_rotate_left(v[0], 5) + mixed + v[4] + w[i];
            v[4] = v[3]; v[3] = v[2]; v[2] = xenith_rotate_left(v[1], 30); v[1] = v[0]; v[0] = next;
        }
        for (int i = 0; i < 5; i++) state[i] += v[i];
    }
    for (int i = 0; i < 20; i++) result[i] = (unsigned char)(state[i / 4] >> (24 - i % 4 * 8));
    out[0] = (int64_t)(intptr_t)xenith_bytes_new(result, 20);
}
static int xenith_same(const unsigned char *left, const unsigned char *right, int64_t length) { volatile unsigned char different = 0; for (int64_t i = 0; i < length; i++) different |= left[i] ^ right[i]; return !different; }
void xenith_host_crypto_sha256(void *raw, int64_t *out) { XenithList *data = raw; XenithSha256 hash; unsigned char result[32]; xenith_sha256_begin(&hash); xenith_sha256_add(&hash, data->data, (size_t)data->length); xenith_sha256_end(&hash, result); out[0] = (int64_t)(intptr_t)xenith_bytes_new(result, 32); }
void xenith_host_crypto_hmac_sha256(void *raw_key, void *raw, int64_t *out) { XenithList *key = raw_key, *data = raw; XenithHmac hmac; unsigned char result[32]; xenith_hmac_begin(&hmac, key->data, (size_t)key->length); xenith_sha256_add(&hmac.inner, data->data, (size_t)data->length); xenith_hmac_end(&hmac, result); out[0] = (int64_t)(intptr_t)xenith_bytes_new(result, 32); }
void xenith_host_crypto_same(void *raw_left, void *raw_right, int64_t *out) { XenithList *left = raw_left, *right = raw_right; out[0] = left->length == right->length && xenith_same(left->data, right->data, left->length); }

static const char *const xenith_base64_letters[2] = {"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"};
// `out` needs 4 bytes for every 3 that are started. Gives how many it wrote.
static int64_t xenith_base64_write(const unsigned char *data, int64_t length, int url, int pads, unsigned char *out) {
    const char *letters = xenith_base64_letters[url]; int64_t used = 0;
    for (int64_t i = 0; i < length; i += 3) {
        int64_t left = length - i; uint32_t bits = (uint32_t)data[i] << 16 | (left > 1 ? (uint32_t)data[i + 1] << 8 : 0) | (left > 2 ? data[i + 2] : 0);
        out[used++] = letters[bits >> 18]; out[used++] = letters[bits >> 12 & 63];
        if (left > 1) out[used++] = letters[bits >> 6 & 63]; else if (pads) out[used++] = '=';
        if (left > 2) out[used++] = letters[bits & 63]; else if (pads) out[used++] = '=';
    }
    return used;
}
static int xenith_base64_value(unsigned char c, int url) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    return c == (url ? '-' : '+') ? 62 : c == (url ? '_' : '/') ? 63 : -1;
}
// `out` needs 3 bytes for every 4 letters. Gives how many it wrote, or -1. Each value has
// only one text: what a text has beyond its last byte must be zero.
static int64_t xenith_base64_read(const unsigned char *text, int64_t length, int url, int pads, unsigned char *out) {
    if (pads) {
        if (length % 4) return -1;
        if (length && text[length - 1] == '=') { length--; if (text[length - 1] == '=') length--; }
    }
    if (length % 4 == 1) return -1;
    int64_t used = 0; uint32_t bits = 0; int count = 0;
    for (int64_t i = 0; i < length; i++) {
        int value = xenith_base64_value(text[i], url); if (value < 0) return -1;
        bits = bits << 6 | (uint32_t)value; count += 6;
        if (count >= 8) { count -= 8; out[used++] = (unsigned char)(bits >> count); bits &= (1u << count) - 1; }
    }
    return bits ? -1 : used;
}
void xenith_host_bytes_to_base64(void *raw, int64_t url, int64_t *out) {
    XenithList *data = raw; out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0; if (!data->length) return;
    unsigned char *text = xenith_text_alloc((data->length + 2) / 3 * 4); if (!text) return;
    out[0] = (int64_t)(intptr_t)text; out[1] = xenith_base64_write(data->data, data->length, (int)url, !url, text);
}
void xenith_host_bytes_from_base64(const unsigned char *text, int64_t length, int64_t url, int64_t *out) {
    XenithList *data = xenith_list_new(length / 4 * 3 + 3, 1); out[0] = (int64_t)(intptr_t)data; out[1] = 0;
    if (xenith_error_pending()) return;
    int64_t used = xenith_base64_read(text, length, (int)url, !url, data->data);
    data->length = used < 0 ? 0 : used; out[1] = used >= 0;
}

// A stored password is `$scrypt$ln=15,r=8,p=3$salt$hash`, the usual form for scrypt, with
// base64 that has no `=`. It takes 32 MB and is one of the settings that OWASP recommends.
#define XENITH_SALT 16
#define XENITH_KEY 32
typedef struct { unsigned char *password; size_t length; unsigned char salt[64], key[64], result[64]; size_t salt_length, key_length; int log_n, r, p, done; } XenithPassword;
static void xenith_password_run(void *raw) { XenithPassword *it = raw; it->done = xenith_scrypt(it->password, it->length, it->salt, it->salt_length, it->log_n, (size_t)it->r, (size_t)it->p, it->result, it->key_length); }
static int xenith_password_hash(XenithPassword *it, const unsigned char *password, int64_t length) {
    // A copy, because other tasks run in the meantime.
    it->password = malloc((size_t)length + 1); it->length = (size_t)length; it->done = 0;
    if (it->password) { memcpy(it->password, password, (size_t)length); xenith_blocking(xenith_password_run, it); free(it->password); }
    if (!it->done) xenith_raise("no memory left to hash a password", "XEN300", "Crypto Error");
    return it->done;
}
static void xenith_password_usual(XenithPassword *it) { memset(it, 0, sizeof(*it)); it->log_n = 15; it->r = 8; it->p = 3; it->salt_length = XENITH_SALT; it->key_length = XENITH_KEY; }
void xenith_host_crypto_hash_password(const unsigned char *password, int64_t length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    XenithPassword it; xenith_password_usual(&it);
    if (!xenith_random_fill(it.salt, XENITH_SALT)) { xenith_raise("operating system random source is unavailable", "XEN300", "Crypto Error"); return; }
    if (!xenith_password_hash(&it, password, length)) return;
    unsigned char text[128]; int64_t used = snprintf((char *)text, sizeof(text), "$scrypt$ln=%d,r=%d,p=%d$", it.log_n, it.r, it.p);
    used += xenith_base64_write(it.salt, XENITH_SALT, 0, 0, text + used); text[used++] = '$';
    used += xenith_base64_write(it.result, XENITH_KEY, 0, 0, text + used);
    unsigned char *result; int64_t size; xenith_text(text, used, &result, &size); out[0] = (int64_t)(intptr_t)result; out[1] = size;
}
// Reads a number after `name`, and moves on to what is after it.
static int xenith_password_number(const char **at, const char *name, int most) {
    size_t size = strlen(name); if (strncmp(*at, name, size)) return 0;
    *at += size; int value = 0, digits = 0;
    while (**at >= '0' && **at <= '9' && digits < 6) { value = value * 10 + (**at - '0'); (*at)++; digits++; }
    return digits && value <= most ? value : 0;
}
static int xenith_password_read(XenithPassword *it, const unsigned char *stored, int64_t length) {
    char text[256]; if (length <= 0 || length >= (int64_t)sizeof(text) || memchr(stored, 0, (size_t)length)) return 0;
    memcpy(text, stored, (size_t)length); text[length] = 0; const char *at = text;
    it->log_n = xenith_password_number(&at, "$scrypt$ln=", 20); it->r = xenith_password_number(&at, ",r=", 32); it->p = xenith_password_number(&at, ",p=", 16);
    if (!it->log_n || !it->r || !it->p || *at++ != '$' || (int64_t)it->r << it->log_n > INT64_C(1) << 21) return 0;
    const char *end = strchr(at, '$'); if (!end || end - at > 86 || strlen(end + 1) > 86) return 0;
    int64_t salt = xenith_base64_read((const unsigned char *)at, end - at, 0, 0, it->salt), key = xenith_base64_read((const unsigned char *)end + 1, (int64_t)strlen(end + 1), 0, 0, it->key);
    if (salt < 8 || key < 16) return 0;
    it->salt_length = (size_t)salt; it->key_length = (size_t)key;
    return 1;
}
// With a stored text that isn't a hash it takes as long, so that the time doesn't tell
// whether there is an account.
void xenith_host_crypto_check_password(const unsigned char *password, int64_t length, const unsigned char *stored, int64_t stored_length, int64_t *out) {
    XenithPassword it; xenith_password_usual(&it); out[0] = 0;
    int known = xenith_password_read(&it, stored, stored_length); if (!known) xenith_password_usual(&it);
    if (xenith_password_hash(&it, password, length)) out[0] = xenith_same(it.result, it.key, (int64_t)it.key_length) && known;
}

// MD5, which only old protocols still ask for.
static const uint32_t xenith_md5_round[64] = {
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391};
static void xenith_md5_block(uint32_t *state, const unsigned char *block) {
    static const int turns[4][4] = {{7, 12, 17, 22}, {5, 9, 14, 20}, {4, 11, 16, 23}, {6, 10, 15, 21}};
    uint32_t a = state[0], b = state[1], c = state[2], d = state[3];
    for (int i = 0; i < 64; i++) {
        uint32_t mixed; int at;
        if (i < 16) { mixed = (b & c) | (~b & d); at = i; }
        else if (i < 32) { mixed = (d & b) | (~d & c); at = (5 * i + 1) % 16; }
        else if (i < 48) { mixed = b ^ c ^ d; at = (3 * i + 5) % 16; }
        else { mixed = c ^ (b | ~d); at = 7 * i % 16; }
        const unsigned char *word = block + at * 4;
        uint32_t next = a + mixed + xenith_md5_round[i] + ((uint32_t)word[0] | (uint32_t)word[1] << 8 | (uint32_t)word[2] << 16 | (uint32_t)word[3] << 24);
        a = d; d = c; c = b; b += xenith_rotate_left(next, turns[i / 16][i % 4]);
    }
    state[0] += a; state[1] += b; state[2] += c; state[3] += d;
}
void xenith_host_crypto_md5(void *raw, int64_t *out) {
    XenithList *data = raw; uint32_t state[4] = {0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476};
    size_t length = (size_t)data->length, whole = length / 64 * 64, left = length - whole;
    for (size_t at = 0; at < whole; at += 64) xenith_md5_block(state, data->data + at);
    unsigned char end[128] = {0}, hash[16]; if (left) memcpy(end, data->data + whole, left);
    end[left] = 0x80; size_t size = left < 56 ? 64 : 128; uint64_t bits = (uint64_t)length * 8;
    for (int i = 0; i < 8; i++) end[size - 8 + (size_t)i] = (unsigned char)(bits >> (8 * i));
    for (size_t at = 0; at < size; at += 64) xenith_md5_block(state, end + at);
    for (int i = 0; i < 16; i++) hash[i] = (unsigned char)(state[i / 4] >> (i % 4 * 8));
    out[0] = (int64_t)(intptr_t)xenith_bytes_new(hash, 16);
}
