// Decimal numbers, dates and UUIDs, for std::decimal, std::time and std::uuid.

#define XENITH_DECIMAL_PLACES 18

// A decimal is `units` divided by ten to the power of `places`. Each number has one form, the
// one with the fewest places, so equal numbers are equal field by field too.
static int xenith_decimal_store(__int128 units, int places, int64_t *out) {
    while (places > 0 && units % 10 == 0) { units /= 10; places--; }
    int last = 0;
    while (places > XENITH_DECIMAL_PLACES) { last = (int)(units % 10); units /= 10; places--; }
    if (last >= 5) units++;
    if (last <= -5) units--;
    while (places > 0 && units % 10 == 0) { units /= 10; places--; }
    if (units > INT64_MAX || units < INT64_MIN) return 0;
    out[0] = (int64_t)units; out[1] = places;
    return 1;
}
static __int128 xenith_ten_to(int power) { __int128 result = 1; while (power-- > 0) result *= 10; return result; }
void xenith_host_decimal_read(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = out[1] = out[2] = 0;
    int64_t i = 0; int negative = 0, places = 0, digits = 0, point = 0; __int128 units = 0;
    if (i < length && (text[i] == '-' || text[i] == '+')) negative = text[i++] == '-';
    for (; i < length; i++) {
        if (text[i] == '.' && !point && digits) { point = 1; if (i + 1 == length) return; continue; }
        if (text[i] < '0' || text[i] > '9') return;
        digits++;
        if (point && places >= 2 * XENITH_DECIMAL_PLACES) { if (text[i] != '0') return; continue; }
        if (units > ((__int128)1 << 122)) return;
        units = units * 10 + (text[i] - '0'); places += point;
    }
    if (!digits) return;
    // A number that would lose digits is refused, not rounded.
    while (places > 0 && units % 10 == 0) { units /= 10; places--; }
    if (places > XENITH_DECIMAL_PLACES) return;
    out[2] = xenith_decimal_store(negative ? -units : units, places, out);
}
void xenith_host_decimal_operate(const unsigned char *name, int64_t length, int64_t left, int64_t left_places, int64_t right, int64_t right_places, int64_t *out) {
    (void)length; out[0] = out[1] = 0;
    int a = (int)left_places, b = (int)right_places, places = a > b ? a : b, fits = 0;
    __int128 x = left, y = right;
    if (name[0] == '*') fits = xenith_decimal_store(x * y, a + b, out);
    else if (name[0] == '/') {
        if (!right) { xenith_raise("a decimal can't be divided by zero", "XEN300", "Decimal Error"); return; }
        // As many places as fit, and then the last one is rounded.
        for (places = XENITH_DECIMAL_PLACES; places >= 0 && !fits; places--) {
            int power = places - a + b; __int128 top = x, bottom = y;
            if (power > 0 && __builtin_mul_overflow(top, xenith_ten_to(power), &top)) continue;
            if (power < 0 && __builtin_mul_overflow(bottom, xenith_ten_to(-power), &bottom)) continue;
            __int128 quotient = top / bottom, rest = top % bottom;
            if (rest < 0) rest = -rest;
            __int128 size = bottom < 0 ? -bottom : bottom;
            if (rest >= size - rest) quotient += (left < 0) == (right < 0) ? 1 : -1;
            fits = xenith_decimal_store(quotient, places, out);
        }
    } else {
        x *= xenith_ten_to(places - a); y *= xenith_ten_to(places - b);
        if (name[0] == '<') { out[0] = x < y ? -1 : x > y; return; }
        fits = xenith_decimal_store(name[0] == '+' ? x + y : x - y, places, out);
    }
    if (!fits) xenith_raise("the result doesn't fit in a decimal", "XEN300", "Decimal Error");
}
// Half goes away from zero, as on a receipt: 0.125 becomes 0.13.
void xenith_host_decimal_round(int64_t units, int64_t places, int64_t wanted, int64_t *out) {
    out[0] = units; out[1] = places;
    if (wanted < 0 || wanted > XENITH_DECIMAL_PLACES) { xenith_raise("a decimal has 0 to 18 places", "XEN300", "Decimal Error"); return; }
    if (places <= wanted) return;
    __int128 size = xenith_ten_to((int)(places - wanted)), value = units, rest = value % size;
    value /= size;
    if ((rest < 0 ? -rest : rest) * 2 >= size) value += units < 0 ? -1 : 1;
    xenith_decimal_store(value, (int)wanted, out);
}
// At least `least` places, with zeros at the end: 12.5 with 2 is `12.50`.
void xenith_host_decimal_text(int64_t units, int64_t places, int64_t least, int64_t *out) {
    char buffer[64]; int at = sizeof(buffer);
    uint64_t rest = units < 0 ? -(uint64_t)units : (uint64_t)units;
    for (int64_t zeros = places; zeros < least && zeros < XENITH_DECIMAL_PLACES; zeros++) buffer[--at] = '0';
    int64_t shown = places > least ? places : least;
    if (shown > XENITH_DECIMAL_PLACES) shown = XENITH_DECIMAL_PLACES;
    for (int64_t digit = 0; digit < places; digit++) { buffer[--at] = '0' + rest % 10; rest /= 10; }
    if (shown > 0) buffer[--at] = '.';
    do { buffer[--at] = '0' + rest % 10; rest /= 10; } while (rest);
    if (units < 0) buffer[--at] = '-';
    xenith_host_text(out, buffer + at, sizeof(buffer) - at);
}
void xenith_host_decimal_float(int64_t units, int64_t places, int64_t *out) {
    int64_t text[2]; xenith_host_decimal_text(units, places, 0, text);
    char buffer[64]; memcpy(buffer, (const char *)(intptr_t)text[0], (size_t)text[1]); buffer[text[1]] = 0;
    xenith_release((void *)(intptr_t)text[0]);
    double value = strtod(buffer, NULL); memcpy(out, &value, 8);
}

// Days from 1970-01-01 to a date and back, in the calendar that is used today.
static int64_t xenith_days_from(int64_t year, int month, int day) {
    year -= month <= 2;
    int64_t era = (year >= 0 ? year : year - 399) / 400, of_era = year - era * 400;
    int64_t of_year = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1;
    return era * 146097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719468;
}
static void xenith_date_from(int64_t days, int64_t *year, int *month, int *day) {
    days += 719468;
    int64_t era = (days >= 0 ? days : days - 146096) / 146097, of_era = days - era * 146097;
    int64_t years = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146096) / 365;
    int64_t of_year = of_era - (365 * years + years / 4 - years / 100), shifted = (5 * of_year + 2) / 153;
    *day = (int)(of_year - (153 * shifted + 2) / 5 + 1);
    *month = (int)(shifted < 10 ? shifted + 3 : shifted - 9);
    *year = years + era * 400 + (*month <= 2);
}
static int xenith_date_number(const unsigned char *text, int64_t length, int64_t *at, int digits, int least, int most, int *out) {
    if (*at + digits > length) return 0;
    int value = 0;
    for (int i = 0; i < digits; i++) { unsigned char c = text[(*at)++]; if (c < '0' || c > '9') return 0; value = value * 10 + (c - '0'); }
    *out = value;
    return value >= least && value <= most;
}
// `2026-12-28T14:30:00.5+01:00`. The time can be missing, and without a zone it is UTC.
void xenith_host_date_read(const unsigned char *text, int64_t length, int64_t *out) {
    static const int lengths[] = {31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    out[0] = out[1] = 0;
    int64_t at = 0, micros = 0; int year, month, day, hour = 0, minute = 0, second = 0, zone = 0;
    if (!xenith_date_number(text, length, &at, 4, 1, 9999, &year) || at >= length || text[at++] != '-') return;
    if (!xenith_date_number(text, length, &at, 2, 1, 12, &month) || at >= length || text[at++] != '-') return;
    if (!xenith_date_number(text, length, &at, 2, 1, lengths[month - 1], &day)) return;
    if (month == 2 && day == 29 && (year % 4 || (year % 100 == 0 && year % 400))) return;
    if (at < length) {
        if (text[at] != 'T' && text[at] != 't' && text[at] != ' ') return;
        at++;
        if (!xenith_date_number(text, length, &at, 2, 0, 23, &hour) || at >= length || text[at++] != ':') return;
        if (!xenith_date_number(text, length, &at, 2, 0, 59, &minute)) return;
        if (at < length && text[at] == ':') {
            at++;
            if (!xenith_date_number(text, length, &at, 2, 0, 59, &second)) return;
            if (at < length && text[at] == '.') {
                int64_t start = ++at, part = 100000;
                for (; at < length && text[at] >= '0' && text[at] <= '9'; at++) { micros += (text[at] - '0') * part; part /= 10; }
                if (at == start) return;
            }
        }
        if (at < length && (text[at] == 'Z' || text[at] == 'z')) at++;
        else if (at < length && (text[at] == '+' || text[at] == '-')) {
            int sign = text[at++] == '-' ? -1 : 1, hours, minutes = 0;
            if (!xenith_date_number(text, length, &at, 2, 0, 23, &hours)) return;
            if (at < length && text[at] == ':') at++;
            if (at < length && !xenith_date_number(text, length, &at, 2, 0, 59, &minutes)) return;
            zone = sign * (hours * 60 + minutes);
        }
        if (at != length) return;
    }
    int64_t seconds = xenith_days_from(year, month, day) * 86400 + hour * 3600 + minute * 60 + second - (int64_t)zone * 60;
    out[0] = seconds * 1000000 + micros; out[1] = 1;
}
// Year, month, day, hour, minute, second, and the day of the week from 1 for Monday.
void xenith_host_date_parts(int64_t micros, int64_t *out) {
    int64_t seconds = micros / 1000000 - (micros % 1000000 < 0), days = seconds / 86400 - (seconds % 86400 < 0), rest = seconds - days * 86400;
    int64_t year; int month, day; xenith_date_from(days, &year, &month, &day);
    int64_t weekday = (days + 3) % 7;
    out[0] = year; out[1] = month; out[2] = day; out[3] = rest / 3600; out[4] = rest / 60 % 60; out[5] = rest % 60;
    out[6] = (weekday < 0 ? weekday + 7 : weekday) + 1;
}
void xenith_host_date_text(int64_t micros, int64_t *out) {
    int64_t parts[7]; xenith_host_date_parts(micros, parts);
    char buffer[96]; int64_t fraction = micros % 1000000; if (fraction < 0) fraction += 1000000;
    int size = snprintf(buffer, sizeof(buffer), "%04lld-%02lld-%02lldT%02lld:%02lld:%02lld", (long long)parts[0], (long long)parts[1], (long long)parts[2], (long long)parts[3], (long long)parts[4], (long long)parts[5]);
    if (fraction) {
        size += snprintf(buffer + size, sizeof(buffer) - (size_t)size, ".%06lld", (long long)fraction);
        while (buffer[size - 1] == '0') size--;
    }
    buffer[size++] = 'Z';
    xenith_host_text(out, buffer, size);
}
void xenith_host_date_now(int64_t *out) {
    struct timespec now; out[0] = 0;
    if (clock_gettime(CLOCK_REALTIME, &now)) { xenith_raise("unable to read the clock", "XEN300", "Time Error"); return; }
    out[0] = (int64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

// A UUID in small letters, or an empty text if it isn't one.
void xenith_host_uuid_read(const unsigned char *text, int64_t length, int64_t *out) {
    char small[36];
    int valid = length == 36;
    for (int i = 0; valid && i < 36; i++) {
        unsigned char c = text[i];
        if (i == 8 || i == 13 || i == 18 || i == 23) valid = c == '-';
        else { if (c >= 'A' && c <= 'F') c += 'a' - 'A'; valid = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); }
        small[i] = (char)c;
    }
    xenith_host_text(out, small, valid ? 36 : 0);
}
void xenith_host_uuid_new(int64_t *out) {
    static const char digits[] = "0123456789abcdef";
    unsigned char bytes[16]; char text[36]; int at = 0;
    if (!xenith_random_fill(bytes, sizeof(bytes))) { xenith_host_text(out, text, 0); xenith_raise("operating system random source is unavailable", "XEN300", "Random Error"); return; }
    // Version 4, which is random, in the usual variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x40; bytes[8] = (bytes[8] & 0x3f) | 0x80;
    for (int i = 0; i < 16; i++) {
        if (i == 4 || i == 6 || i == 8 || i == 10) text[at++] = '-';
        text[at++] = digits[bytes[i] >> 4]; text[at++] = digits[bytes[i] & 15];
    }
    xenith_host_text(out, text, 36);
}
