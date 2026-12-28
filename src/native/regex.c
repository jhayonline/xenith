// Regular expressions, for std::regex. A pattern becomes a small program, and every way to
// match it is followed at the same time (Pike's way), one character of the text after the
// other. So no pattern can take longer than its size times the length of the text.

#define XENITH_REGEX_STEPS 10000
#define XENITH_REGEX_DEPTH 100
#define XENITH_REGEX_GROUPS 50
#define XENITH_REGEX_REPEAT 1000
#define XENITH_REGEX_KEPT 32
#define XENITH_LAST_CHARACTER 0x10FFFF

enum { XENITH_RX_EMPTY, XENITH_RX_CHAR, XENITH_RX_CLASS, XENITH_RX_SEQUENCE, XENITH_RX_EITHER, XENITH_RX_REPEAT, XENITH_RX_GROUP, XENITH_RX_ASSERT, XENITH_RX_SPLIT, XENITH_RX_JUMP, XENITH_RX_SAVE, XENITH_RX_MATCH };
enum { XENITH_RX_TEXT_START, XENITH_RX_TEXT_END, XENITH_RX_LINE_START, XENITH_RX_LINE_END, XENITH_RX_WORD, XENITH_RX_NO_WORD };
enum { XENITH_RX_NO_CASE = 1, XENITH_RX_LINES = 2, XENITH_RX_DOT_ALL = 4 };

typedef struct { uint32_t low, high; } XenithRxRange;
// Bits for the ASCII characters, and the ranges for all others. Both already say what matches
// if the class starts with `^`, except that the ranges need `negated`.
typedef struct { uint64_t ascii[2]; int first, count, negated; } XenithRxClass;
// A part of the pattern. `child` is the first of its parts, and `next` the one after it.
typedef struct { int kind, child, next, depth, least, most, lazy; uint32_t value; } XenithRxNode;
typedef struct { int kind, a, b; uint32_t value; } XenithRxStep;
typedef struct { int *order, *place, count; int64_t *slots; } XenithRxThreads;
typedef struct { int step, slot; int64_t before; } XenithRxTodo;

typedef struct {
    unsigned char *pattern; int64_t length;
    XenithRxRange *ranges; int range_count, range_room;
    XenithRxClass *classes; int class_count, class_room;
    XenithRxNode *nodes; int node_count, node_room;
    XenithRxStep *steps; int step_count, step_room;
    int groups, slot_count, work;
    // Where the names of the groups are in the pattern.
    int64_t names[XENITH_REGEX_GROUPS + 1][2];
    // Only for texts that match from their first character on.
    int anchored;
    // Which bytes a match can start with. Without `filtered`, any, or it can be empty.
    unsigned char starts[256]; int filtered;
    XenithRxThreads now, then; XenithRxTodo *todo; int64_t *slots;
    int64_t at; int depth, flags; int no_memory;
    char problem[160];
} XenithRegex;

static void xenith_rx_threads_free(XenithRxThreads *threads) { free(threads->order); free(threads->place); free(threads->slots); }
static void xenith_rx_free(XenithRegex *rx) {
    if (!rx) return;
    free(rx->pattern); free(rx->ranges); free(rx->classes); free(rx->nodes); free(rx->steps); free(rx->todo); free(rx->slots);
    xenith_rx_threads_free(&rx->now); xenith_rx_threads_free(&rx->then);
    free(rx);
}
// Makes room for one more item. The place of a failed one is 0, which always exists once
// there was one, and `no_memory` ends the work.
static int xenith_rx_room(XenithRegex *rx, void **items, int *count, int *room, size_t size) {
    if (*count == *room) {
        int wanted = *room ? *room * 2 : 16;
        void *grown = realloc(*items, (size_t)wanted * size);
        if (!grown) { rx->no_memory = 1; return 0; }
        *items = grown; *room = wanted;
    }
    memset((char *)*items + (size_t)*count * size, 0, size);
    (*count)++;
    return 1;
}
static int xenith_rx_failed(const XenithRegex *rx) { return rx->no_memory || rx->problem[0]; }

// The character at `at`, and its bytes in `width`. A wrong byte is a character of its own.
static int32_t xenith_rx_decode(const unsigned char *text, int64_t length, int64_t at, int *width) {
    unsigned char first = text[at]; *width = 1;
    if (first < 0x80) return first;
    int size = first >= 0xF0 ? 4 : first >= 0xE0 ? 3 : first >= 0xC0 ? 2 : 1;
    if (size == 1 || at + size > length) return 0xFFFD;
    int32_t value = first & (0xFF >> (size + 1));
    for (int i = 1; i < size; i++) { if ((text[at + i] & 0xC0) != 0x80) return 0xFFFD; value = value << 6 | (text[at + i] & 0x3F); }
    *width = size;
    return value;
}

// --- From the pattern to its parts ---

static void xenith_rx_problem(XenithRegex *rx, int64_t at, const char *message) {
    if (xenith_rx_failed(rx)) return;
    int64_t place = 1;
    for (int64_t i = 0; i < at && i < rx->length; i++) place += (rx->pattern[i] & 0xC0) != 0x80;
    snprintf(rx->problem, sizeof(rx->problem), "%s, at character %lld", message, (long long)place);
}
static int xenith_rx_peek(const XenithRegex *rx) { return rx->at < rx->length ? rx->pattern[rx->at] : -1; }
static int xenith_rx_take(XenithRegex *rx, const char *part) {
    int64_t size = (int64_t)strlen(part);
    if (rx->length - rx->at < size || memcmp(rx->pattern + rx->at, part, (size_t)size)) return 0;
    rx->at += size;
    return 1;
}
static uint32_t xenith_rx_character(XenithRegex *rx) { int width; uint32_t value = (uint32_t)xenith_rx_decode(rx->pattern, rx->length, rx->at, &width); rx->at += width; return value; }
static int xenith_rx_node(XenithRegex *rx, int kind, uint32_t value) {
    if (!xenith_rx_room(rx, (void **)&rx->nodes, &rx->node_count, &rx->node_room, sizeof(XenithRxNode))) return 0;
    XenithRxNode *node = &rx->nodes[rx->node_count - 1];
    node->kind = kind; node->value = value; node->child = node->next = -1;
    return rx->node_count - 1;
}
static void xenith_rx_range(XenithRegex *rx, uint32_t low, uint32_t high) {
    if (xenith_rx_room(rx, (void **)&rx->ranges, &rx->range_count, &rx->range_room, sizeof(XenithRxRange))) rx->ranges[rx->range_count - 1] = (XenithRxRange){low, high};
}
// The ranges of `\d`, `\w` and `\s`, or of everything else for `\D`, `\W` and `\S`.
static int xenith_rx_known_class(XenithRegex *rx, int name) {
    static const XenithRxRange digits[] = {{'0', '9'}}, words[] = {{'0', '9'}, {'A', 'Z'}, {'_', '_'}, {'a', 'z'}}, spaces[] = {{'\t', '\r'}, {' ', ' '}};
    int lower = name | 32;
    const XenithRxRange *ranges = lower == 'd' ? digits : lower == 'w' ? words : lower == 's' ? spaces : NULL;
    if (!ranges) return 0;
    int count = lower == 'd' ? 1 : lower == 'w' ? 4 : 2;
    uint32_t from = 0;
    for (int i = 0; i < count; i++) {
        if (name == lower) xenith_rx_range(rx, ranges[i].low, ranges[i].high);
        else { if (from < ranges[i].low) xenith_rx_range(rx, from, ranges[i].low - 1); from = ranges[i].high + 1; }
    }
    if (name != lower) xenith_rx_range(rx, from, XENITH_LAST_CHARACTER);
    return 1;
}
// Makes a class of the ranges since `first`.
static int xenith_rx_class(XenithRegex *rx, int first, int negated) {
    int end = rx->range_count;
    for (int i = first; i < end && (rx->flags & XENITH_RX_NO_CASE); i++) {
        XenithRxRange range = rx->ranges[i];
        for (int upper = 0; upper < 2; upper++) {
            uint32_t a = upper ? 'A' : 'a', low = range.low > a ? range.low : a, high = range.high < a + 25 ? range.high : a + 25;
            if (low <= high) xenith_rx_range(rx, low ^ 32, high ^ 32);
        }
    }
    if (!xenith_rx_room(rx, (void **)&rx->classes, &rx->class_count, &rx->class_room, sizeof(XenithRxClass))) return 0;
    XenithRxClass *made = &rx->classes[rx->class_count - 1];
    made->first = first; made->count = rx->range_count - first; made->negated = negated;
    for (uint32_t c = 0; c < 128; c++) {
        int inside = 0;
        for (int i = first; i < rx->range_count && !inside; i++) inside = c >= rx->ranges[i].low && c <= rx->ranges[i].high;
        if (inside != negated) made->ascii[c / 64] |= (uint64_t)1 << (c % 64);
    }
    return xenith_rx_node(rx, XENITH_RX_CLASS, (uint32_t)(rx->class_count - 1));
}
static int xenith_rx_literal(XenithRegex *rx, uint32_t c) {
    int letter = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
    if (!letter || !(rx->flags & XENITH_RX_NO_CASE)) return xenith_rx_node(rx, XENITH_RX_CHAR, c);
    int first = rx->range_count;
    xenith_rx_range(rx, c, c);
    return xenith_rx_class(rx, first, 0);
}
static int xenith_rx_hex(int c) { return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1; }
// The character that an escape stands for, after its `\`.
static uint32_t xenith_rx_escape(XenithRegex *rx) {
    int64_t start = rx->at - 1;
    if (rx->at >= rx->length) { xenith_rx_problem(rx, start, "the pattern ends with a `\\`"); return 0; }
    uint32_t c = xenith_rx_character(rx);
    switch (c) {
        case 'n': return '\n';
        case 'r': return '\r';
        case 't': return '\t';
        case 'f': return '\f';
        case 'v': return '\v';
        case 'x': {
            uint32_t value = 0; int digits = 0, braces = xenith_rx_take(rx, "{"), digit;
            while (digits < (braces ? 6 : 2) && (digit = xenith_rx_hex(xenith_rx_peek(rx))) >= 0) { value = value * 16 + (uint32_t)digit; digits++; rx->at++; }
            int whole = braces ? digits > 0 && xenith_rx_take(rx, "}") : digits == 2;
            if (!whole || value > XENITH_LAST_CHARACTER) xenith_rx_problem(rx, start, "`\\x` needs two hexadecimal digits, or a character such as `\\x{1F600}`");
            return value;
        }
    }
    if (c >= '1' && c <= '9') xenith_rx_problem(rx, start, "a pattern can't refer back to a group");
    else if (c == 'p' || c == 'P') xenith_rx_problem(rx, start, "`\\p` isn't supported: write the characters in `[...]`");
    else if (c >= 128 || (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')) xenith_rx_problem(rx, start, "there is no such escape");
    return c;
}
// `[...]`, after the first bracket.
static int xenith_rx_set(XenithRegex *rx) {
    int64_t start = rx->at - 1;
    int negated = xenith_rx_take(rx, "^"), first = rx->range_count;
    for (int items = 0; !xenith_rx_failed(rx); items++) {
        if (rx->at >= rx->length) { xenith_rx_problem(rx, start, "a `[` has no `]`"); break; }
        if (items && xenith_rx_take(rx, "]")) break;
        int64_t place = rx->at;
        if (rx->pattern[place] == '[') { xenith_rx_problem(rx, place, "write `\\[` for a bracket inside `[...]`"); break; }
        uint32_t low = xenith_rx_character(rx);
        if (low == '\\') {
            if (rx->at < rx->length && xenith_rx_known_class(rx, rx->pattern[rx->at])) { rx->at++; continue; }
            low = xenith_rx_escape(rx);
        }
        uint32_t high = low;
        if (xenith_rx_peek(rx) == '-' && rx->at + 1 < rx->length && rx->pattern[rx->at + 1] != ']') {
            rx->at++;
            high = xenith_rx_character(rx);
            if (high == '\\') high = xenith_rx_escape(rx);
            if (high < low) xenith_rx_problem(rx, place, "this range ends before it starts");
        }
        xenith_rx_range(rx, low, high);
    }
    return xenith_rx_class(rx, first, negated);
}
static int xenith_rx_either(XenithRegex *rx);
// What follows `(?` in flags such as `(?i)` and `(?i:...)`.
static void xenith_rx_read_flags(XenithRegex *rx) {
    int off = 0;
    for (;; rx->at++) {
        int c = xenith_rx_peek(rx), flag = c == 'i' ? XENITH_RX_NO_CASE : c == 'm' ? XENITH_RX_LINES : c == 's' ? XENITH_RX_DOT_ALL : 0;
        if (c == '-' && !off) { off = 1; continue; }
        if (!flag) return;
        rx->flags = off ? rx->flags & ~flag : rx->flags | flag;
    }
}
static int xenith_rx_name_part(int c, int first) { return c == '_' || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (!first && c >= '0' && c <= '9'); }
// A part in parentheses, after the first one.
static int xenith_rx_group(XenithRegex *rx) {
    int64_t start = rx->at - 1;
    int flags = rx->flags, group = 1; int64_t name = 0, name_end = 0;
    if (xenith_rx_take(rx, "?")) {
        if (xenith_rx_take(rx, "=") || xenith_rx_take(rx, "!") || xenith_rx_take(rx, "<=") || xenith_rx_take(rx, "<!")) { xenith_rx_problem(rx, start, "a pattern can't look ahead or behind"); return 0; }
        if (xenith_rx_take(rx, "P<") || xenith_rx_take(rx, "<")) {
            name = rx->at;
            while (xenith_rx_name_part(xenith_rx_peek(rx), rx->at == name)) rx->at++;
            name_end = rx->at;
            if (name == name_end || !xenith_rx_take(rx, ">")) { xenith_rx_problem(rx, start, "the name of a group has letters, digits and `_`, as in `(?<year>...)`"); return 0; }
            for (int i = 1; i <= rx->groups; i++) if (rx->names[i][1] - rx->names[i][0] == name_end - name && !memcmp(rx->pattern + rx->names[i][0], rx->pattern + name, (size_t)(name_end - name))) { xenith_rx_problem(rx, start, "two groups have this name"); return 0; }
        } else {
            group = 0;
            xenith_rx_read_flags(rx);
            // The flags of `(?i)` are for the rest of the group around it.
            if (rx->at > start + 2 && xenith_rx_take(rx, ")")) return xenith_rx_node(rx, XENITH_RX_EMPTY, 0);
            if (!xenith_rx_take(rx, ":")) { xenith_rx_problem(rx, start, "after `(?` comes `:`, a name such as `<year>`, or the flags `i`, `m` and `s`"); return 0; }
        }
    }
    int number = 0;
    if (group) {
        if (rx->groups == XENITH_REGEX_GROUPS) { xenith_rx_problem(rx, start, "a pattern can have at most 50 groups: write `(?:...)` for those you don't need"); return 0; }
        number = ++rx->groups; rx->names[number][0] = name; rx->names[number][1] = name_end;
    }
    if (++rx->depth > XENITH_REGEX_DEPTH) { xenith_rx_problem(rx, start, "the pattern has too many parentheses inside each other"); return 0; }
    int inside = xenith_rx_either(rx);
    rx->depth--; rx->flags = flags;
    if (xenith_rx_failed(rx)) return 0;
    if (!xenith_rx_take(rx, ")")) { xenith_rx_problem(rx, start, "a `(` has no `)`"); return 0; }
    if (!group) return inside;
    int node = xenith_rx_node(rx, XENITH_RX_GROUP, (uint32_t)number);
    if (xenith_rx_failed(rx)) return 0;
    rx->nodes[node].child = inside; rx->nodes[node].depth = rx->nodes[inside].depth + 1;
    return node;
}
static int xenith_rx_atom(XenithRegex *rx) {
    int64_t start = rx->at;
    uint32_t c = xenith_rx_character(rx);
    int lines = rx->flags & XENITH_RX_LINES;
    switch (c) {
        case '(': return xenith_rx_group(rx);
        case '[': return xenith_rx_set(rx);
        case '^': return xenith_rx_node(rx, XENITH_RX_ASSERT, lines ? XENITH_RX_LINE_START : XENITH_RX_TEXT_START);
        case '$': return xenith_rx_node(rx, XENITH_RX_ASSERT, lines ? XENITH_RX_LINE_END : XENITH_RX_TEXT_END);
        case '.': {
            int first = rx->range_count;
            if (rx->flags & XENITH_RX_DOT_ALL) xenith_rx_range(rx, 0, XENITH_LAST_CHARACTER);
            else { xenith_rx_range(rx, 0, '\n' - 1); xenith_rx_range(rx, '\n' + 1, XENITH_LAST_CHARACTER); }
            return xenith_rx_class(rx, first, 0);
        }
        case '*': case '+': case '?': case '{': xenith_rx_problem(rx, start, "there is nothing to repeat here: write `\\` before the character to find it"); return 0;
        case '\\': break;
        default: return xenith_rx_literal(rx, c);
    }
    int next = xenith_rx_peek(rx), first = rx->range_count;
    int assertion = next == 'b' ? XENITH_RX_WORD : next == 'B' ? XENITH_RX_NO_WORD : next == 'A' ? XENITH_RX_TEXT_START : next == 'z' ? XENITH_RX_TEXT_END : -1;
    if (assertion >= 0) { rx->at++; return xenith_rx_node(rx, XENITH_RX_ASSERT, (uint32_t)assertion); }
    if (next >= 0 && xenith_rx_known_class(rx, next)) { rx->at++; return xenith_rx_class(rx, first, 0); }
    return xenith_rx_literal(rx, xenith_rx_escape(rx));
}
static int xenith_rx_number(XenithRegex *rx) {
    int value = -1;
    for (int c; (c = xenith_rx_peek(rx)) >= '0' && c <= '9'; rx->at++) { value = (value < 0 ? 0 : value) * 10 + c - '0'; if (value > XENITH_REGEX_REPEAT) value = XENITH_REGEX_REPEAT + 1; }
    return value;
}
static int xenith_rx_repeated(XenithRegex *rx) {
    int node = xenith_rx_atom(rx);
    while (!xenith_rx_failed(rx)) {
        int64_t start = rx->at; int least = 0, most = -1;
        if (xenith_rx_take(rx, "*")) least = 0;
        else if (xenith_rx_take(rx, "+")) least = 1;
        else if (xenith_rx_take(rx, "?")) most = 1;
        else if (xenith_rx_take(rx, "{")) {
            least = xenith_rx_number(rx); most = least;
            if (xenith_rx_take(rx, ",")) most = xenith_rx_number(rx);
            if (least < 0 || !xenith_rx_take(rx, "}")) xenith_rx_problem(rx, start, "a repetition is `{3}`, `{3,}` or `{3,5}`: write `\\{` to find the character");
            else if (least > XENITH_REGEX_REPEAT || most > XENITH_REGEX_REPEAT) xenith_rx_problem(rx, start, "a part can be repeated at most 1000 times");
            else if (most >= 0 && most < least) xenith_rx_problem(rx, start, "this repetition ends before it starts");
        } else break;
        int lazy = xenith_rx_take(rx, "?"), repeat = xenith_rx_node(rx, XENITH_RX_REPEAT, 0);
        if (xenith_rx_failed(rx)) return 0;
        XenithRxNode *made = &rx->nodes[repeat];
        made->child = node; made->least = least; made->most = most; made->lazy = lazy; made->depth = rx->nodes[node].depth + 1;
        if (made->depth > 2 * XENITH_REGEX_DEPTH) xenith_rx_problem(rx, start, "the pattern has too many repetitions inside each other");
        node = repeat;
    }
    return node;
}
// The parts up to a `|`, a `)` or the end, one after the other.
static int xenith_rx_sequence(XenithRegex *rx) {
    int sequence = xenith_rx_node(rx, XENITH_RX_SEQUENCE, 0), last = -1;
    while (!xenith_rx_failed(rx) && rx->at < rx->length && rx->pattern[rx->at] != '|' && rx->pattern[rx->at] != ')') {
        int part = xenith_rx_repeated(rx);
        if (xenith_rx_failed(rx)) return 0;
        if (last < 0) rx->nodes[sequence].child = part; else rx->nodes[last].next = part;
        if (rx->nodes[part].depth >= rx->nodes[sequence].depth) rx->nodes[sequence].depth = rx->nodes[part].depth + 1;
        last = part;
    }
    return sequence;
}
static int xenith_rx_either(XenithRegex *rx) {
    int first = xenith_rx_sequence(rx);
    if (xenith_rx_failed(rx) || xenith_rx_peek(rx) != '|') return first;
    int either = xenith_rx_node(rx, XENITH_RX_EITHER, 0), last = first;
    if (xenith_rx_failed(rx)) return 0;
    rx->nodes[either].child = first; rx->nodes[either].depth = rx->nodes[first].depth + 1;
    while (xenith_rx_take(rx, "|")) {
        int part = xenith_rx_sequence(rx);
        if (xenith_rx_failed(rx)) return 0;
        rx->nodes[last].next = part; last = part;
        if (rx->nodes[part].depth >= rx->nodes[either].depth) rx->nodes[either].depth = rx->nodes[part].depth + 1;
    }
    return either;
}

// --- From the parts to steps ---

static int xenith_rx_step(XenithRegex *rx, int kind, uint32_t value) {
    if (xenith_rx_failed(rx)) return 0;
    if (rx->step_count == XENITH_REGEX_STEPS) { snprintf(rx->problem, sizeof(rx->problem), "the pattern is too large"); return 0; }
    if (!xenith_rx_room(rx, (void **)&rx->steps, &rx->step_count, &rx->step_room, sizeof(XenithRxStep))) return 0;
    rx->steps[rx->step_count - 1].kind = kind; rx->steps[rx->step_count - 1].value = value;
    return rx->step_count - 1;
}
// A step that goes on with either of two, `inside` first unless it is lazy.
static void xenith_rx_choose(XenithRegex *rx, int split, int inside, int outside, int lazy) {
    if (xenith_rx_failed(rx)) return;
    rx->steps[split].a = lazy ? outside : inside; rx->steps[split].b = lazy ? inside : outside;
}
static void xenith_rx_emit(XenithRegex *rx, int index) {
    // Repeated empty parts make no steps, but still take time.
    if (++rx->work > 20 * XENITH_REGEX_STEPS && !xenith_rx_failed(rx)) snprintf(rx->problem, sizeof(rx->problem), "the pattern is too large");
    if (xenith_rx_failed(rx)) return;
    XenithRxNode node = rx->nodes[index];
    switch (node.kind) {
        case XENITH_RX_EMPTY: return;
        case XENITH_RX_SEQUENCE:
            for (int part = node.child; part >= 0; part = rx->nodes[part].next) xenith_rx_emit(rx, part);
            return;
        case XENITH_RX_GROUP:
            xenith_rx_step(rx, XENITH_RX_SAVE, node.value * 2);
            xenith_rx_emit(rx, node.child);
            xenith_rx_step(rx, XENITH_RX_SAVE, node.value * 2 + 1);
            return;
        case XENITH_RX_EITHER: {
            // The jumps to the end are linked through `a` until that is known.
            int jumps = -1;
            for (int part = node.child; part >= 0; part = rx->nodes[part].next) {
                if (rx->nodes[part].next < 0) { xenith_rx_emit(rx, part); break; }
                int split = xenith_rx_step(rx, XENITH_RX_SPLIT, 0);
                xenith_rx_emit(rx, part);
                int jump = xenith_rx_step(rx, XENITH_RX_JUMP, 0);
                if (xenith_rx_failed(rx)) return;
                rx->steps[jump].a = jumps; jumps = jump;
                xenith_rx_choose(rx, split, split + 1, rx->step_count, 0);
            }
            while (!xenith_rx_failed(rx) && jumps >= 0) { int before = rx->steps[jumps].a; rx->steps[jumps].a = rx->step_count; jumps = before; }
            return;
        }
        case XENITH_RX_REPEAT: {
            int start = rx->step_count;
            for (int i = 0; i < node.least; i++) { start = rx->step_count; xenith_rx_emit(rx, node.child); if (xenith_rx_failed(rx)) return; }
            if (node.most < 0) {
                // `x*` is `(x+)?`, so that it ends after a round that takes no character.
                int skip = node.least ? -1 : xenith_rx_step(rx, XENITH_RX_SPLIT, 0);
                if (!node.least) { start = rx->step_count; xenith_rx_emit(rx, node.child); }
                int again = xenith_rx_step(rx, XENITH_RX_SPLIT, 0);
                xenith_rx_choose(rx, again, start, again + 1, node.lazy);
                if (!node.least) xenith_rx_choose(rx, skip, start, rx->step_count, node.lazy);
                return;
            }
            int splits = -1;
            for (int i = node.least; i < node.most; i++) {
                int split = xenith_rx_step(rx, XENITH_RX_SPLIT, 0);
                xenith_rx_emit(rx, node.child);
                if (xenith_rx_failed(rx)) return;
                rx->steps[split].a = splits; splits = split;
            }
            while (splits >= 0) { int before = rx->steps[splits].a; xenith_rx_choose(rx, splits, splits + 1, rx->step_count, node.lazy); splits = before; }
            return;
        }
        default: xenith_rx_step(rx, node.kind, node.value);
    }
}
// Finds the bytes that a match can start with.
static void xenith_rx_find_starts(XenithRegex *rx) {
    int count = 0, *open = rx->now.order, *seen = rx->now.place;
    rx->filtered = 1; open[count++] = 0; seen[0] = 1;
    for (int at = 0; at < count; at++) {
        XenithRxStep *step = &rx->steps[open[at]];
        int next[2] = {-1, -1};
        switch (step->kind) {
            case XENITH_RX_MATCH: rx->filtered = 0; break;
            case XENITH_RX_JUMP: next[0] = step->a; break;
            case XENITH_RX_SPLIT: next[0] = step->a; next[1] = step->b; break;
            case XENITH_RX_CHAR: {
                uint32_t c = step->value;
                rx->starts[c < 0x80 ? c : c < 0x800 ? 0xC0 | c >> 6 : c < 0x10000 ? 0xE0 | c >> 12 : 0xF0 | c >> 18] = 1;
                // A wrong byte in the text counts as this character.
                if (c == 0xFFFD) memset(rx->starts + 128, 1, 128);
                break;
            }
            case XENITH_RX_CLASS: {
                XenithRxClass *set = &rx->classes[step->value];
                for (int c = 0; c < 128; c++) if (set->ascii[c / 64] >> (c % 64) & 1) rx->starts[c] = 1;
                memset(rx->starts + 128, 1, 128);
                break;
            }
            default: next[0] = open[at] + 1;
        }
        for (int i = 0; i < 2; i++) if (next[i] >= 0 && !seen[next[i]]) { seen[next[i]] = 1; open[count++] = next[i]; }
    }
    memset(seen, 0, (size_t)rx->step_count * sizeof(int));
}
static int xenith_rx_threads_new(XenithRxThreads *threads, int steps, int slots) {
    threads->order = calloc((size_t)steps, sizeof(int)); threads->place = calloc((size_t)steps, sizeof(int));
    threads->slots = malloc((size_t)steps * (size_t)slots * sizeof(int64_t));
    return threads->order && threads->place && threads->slots;
}
static XenithRegex *xenith_rx_compile(const unsigned char *pattern, int64_t length) {
    XenithRegex *rx = calloc(1, sizeof(XenithRegex));
    if (!rx) return NULL;
    rx->pattern = malloc((size_t)length + 1);
    if (!rx->pattern) { free(rx); return NULL; }
    memcpy(rx->pattern, pattern, (size_t)length);
    rx->length = length;
    int whole = length > 100000 ? 0 : xenith_rx_either(rx);
    if (length > 100000) snprintf(rx->problem, sizeof(rx->problem), "the pattern is too large");
    if (rx->at < rx->length) xenith_rx_problem(rx, rx->at, "a `)` has no `(`");
    if (!xenith_rx_failed(rx)) xenith_rx_emit(rx, whole);
    xenith_rx_step(rx, XENITH_RX_MATCH, 0);
    free(rx->nodes); rx->nodes = NULL;
    if (rx->problem[0]) return rx;
    rx->slot_count = (rx->groups + 1) * 2;
    rx->todo = malloc((size_t)(3 * rx->step_count + 4) * sizeof(XenithRxTodo));
    rx->slots = malloc((size_t)rx->slot_count * sizeof(int64_t));
    if (rx->no_memory || !rx->todo || !rx->slots || !xenith_rx_threads_new(&rx->now, rx->step_count, rx->slot_count) || !xenith_rx_threads_new(&rx->then, rx->step_count, rx->slot_count)) { xenith_rx_free(rx); return NULL; }
    rx->anchored = rx->steps[0].kind == XENITH_RX_ASSERT && rx->steps[0].value == XENITH_RX_TEXT_START;
    xenith_rx_find_starts(rx);
    return rx;
}
// The program for a pattern. The latest ones are kept, as most are used again and again.
static XenithRegex *xenith_rx_of(const unsigned char *pattern, int64_t length) {
    static _Thread_local XenithRegex *kept[XENITH_REGEX_KEPT];
    uint64_t hash = 14695981039346656037ull;
    for (int64_t i = 0; i < length; i++) hash = (hash ^ pattern[i]) * 1099511628211ull;
    XenithRegex **place = &kept[(hash ^ hash >> 32) % XENITH_REGEX_KEPT];
    if (*place && (*place)->length == length && !memcmp((*place)->pattern, pattern, (size_t)length)) return *place;
    XenithRegex *made = xenith_rx_compile(pattern, length);
    if (!made) { xenith_allocation_failure(); return NULL; }
    xenith_rx_free(*place);
    *place = made;
    return made;
}
// The same, where a wrong pattern is an error.
static XenithRegex *xenith_rx_right(const unsigned char *pattern, int64_t length) {
    XenithRegex *rx = xenith_rx_of(pattern, length);
    if (!rx || !rx->problem[0]) return rx;
    char message[240];
    snprintf(message, sizeof(message), "wrong pattern: %s", rx->problem);
    xenith_raise(message, "XEN300", "Regex Error");
    return NULL;
}

// --- Matching ---

static int xenith_rx_in_class(const XenithRegex *rx, const XenithRxClass *set, int32_t c) {
    if (c < 128) return (int)(set->ascii[c / 64] >> (c % 64) & 1);
    for (int i = set->first; i < set->first + set->count; i++) if ((uint32_t)c >= rx->ranges[i].low && (uint32_t)c <= rx->ranges[i].high) return !set->negated;
    return set->negated;
}
static int xenith_rx_word(const unsigned char *text, int64_t length, int64_t at) { return at >= 0 && at < length && xenith_rx_name_part(text[at], 0); }
static int xenith_rx_holds(uint32_t kind, const unsigned char *text, int64_t length, int64_t at) {
    switch (kind) {
        case XENITH_RX_TEXT_START: return at == 0;
        case XENITH_RX_TEXT_END: return at == length;
        case XENITH_RX_LINE_START: return at == 0 || text[at - 1] == '\n';
        case XENITH_RX_LINE_END: return at == length || text[at] == '\n';
        default: return (xenith_rx_word(text, length, at - 1) != xenith_rx_word(text, length, at)) == (kind == XENITH_RX_WORD);
    }
}
// Follows every step from `first` that takes no character. `rx->slots` has the groups so far.
static void xenith_rx_follow(XenithRegex *rx, XenithRxThreads *threads, int first, const unsigned char *text, int64_t length, int64_t at, int slots) {
    int todo = 0;
    rx->todo[todo++] = (XenithRxTodo){first, -1, 0};
    while (todo) {
        XenithRxTodo item = rx->todo[--todo];
        if (item.slot >= 0) { rx->slots[item.slot] = item.before; continue; }
        for (int step = item.step;;) {
            int place = threads->place[step];
            if (place < threads->count && threads->order[place] == step) break;
            threads->place[step] = threads->count; threads->order[threads->count++] = step;
            XenithRxStep *now = &rx->steps[step];
            if (now->kind == XENITH_RX_JUMP) step = now->a;
            else if (now->kind == XENITH_RX_SPLIT) { rx->todo[todo++] = (XenithRxTodo){now->b, -1, 0}; step = now->a; }
            else if (now->kind == XENITH_RX_SAVE) {
                if ((int)now->value < slots) { rx->todo[todo++] = (XenithRxTodo){0, (int)now->value, rx->slots[now->value]}; rx->slots[now->value] = at; }
                step++;
            } else if (now->kind == XENITH_RX_ASSERT) { if (!xenith_rx_holds(now->value, text, length, at)) break; step++; }
            else { if (slots) memcpy(threads->slots + (int64_t)step * slots, rx->slots, (size_t)slots * sizeof(int64_t)); break; }
        }
    }
}
// Looks for the first match from `start` on. With `slots`, `found` gets where it and its groups
// start and end, or -1; without, this only says whether there is one.
static int xenith_rx_run(XenithRegex *rx, const unsigned char *text, int64_t length, int64_t start, int slots, int64_t *found) {
    XenithRxThreads *now = &rx->now, *then = &rx->then;
    int matched = 0;
    now->count = then->count = 0;
    for (int64_t at = start;;) {
        if (!now->count) {
            if (matched || (rx->anchored && at > 0)) break;
            if (rx->filtered) { while (at < length && !rx->starts[text[at]]) at++; if (at == length) break; }
        }
        if (!matched && !(rx->anchored && at > 0) && (!rx->filtered || (at < length && rx->starts[text[at]]))) {
            for (int i = 0; i < slots; i++) rx->slots[i] = -1;
            if (slots) rx->slots[0] = at;
            xenith_rx_follow(rx, now, 0, text, length, at, slots);
        }
        int width = 0; int32_t c = at < length ? xenith_rx_decode(text, length, at, &width) : -1;
        for (int i = 0; i < now->count; i++) {
            int step = now->order[i]; const XenithRxStep *taken = &rx->steps[step];
            if (taken->kind == XENITH_RX_MATCH) {
                matched = 1;
                if (!slots) return 1;
                memcpy(found, now->slots + (int64_t)step * slots, (size_t)slots * sizeof(int64_t)); found[1] = at;
                // Those after it would only be worse.
                break;
            }
            if (c < 0) continue;
            int fits = taken->kind == XENITH_RX_CHAR ? (uint32_t)c == taken->value : taken->kind == XENITH_RX_CLASS && xenith_rx_in_class(rx, &rx->classes[taken->value], c);
            if (!fits) continue;
            if (slots) memcpy(rx->slots, now->slots + (int64_t)step * slots, (size_t)slots * sizeof(int64_t));
            xenith_rx_follow(rx, then, step + 1, text, length, at + width, slots);
        }
        if (c < 0) break;
        XenithRxThreads *swapped = now; now = then; then = swapped; then->count = 0;
        at += width;
    }
    return matched;
}
// Goes from match to match. An empty one right after another match doesn't count.
static int xenith_rx_next(XenithRegex *rx, const unsigned char *text, int64_t length, int64_t *at, int64_t *last, int slots, int64_t *found) {
    while (*at <= length && xenith_rx_run(rx, text, length, *at, slots, found)) {
        int empty = found[0] == found[1], width = 1;
        if (empty && found[1] < length) xenith_rx_decode(text, length, found[1], &width);
        *at = found[1] + (empty ? width : 0);
        if (empty && found[1] == *last) continue;
        *last = found[1];
        return 1;
    }
    return 0;
}

// --- For std::regex ---

// What is wrong with a pattern, or an empty text.
void xenith_host_regex_problem(const unsigned char *pattern, int64_t pattern_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    XenithRegex *rx = xenith_rx_of(pattern, pattern_length);
    if (rx) xenith_host_text(out, rx->problem, (int64_t)strlen(rx->problem));
}
void xenith_host_regex_matches(const unsigned char *pattern, int64_t pattern_length, const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = 0;
    XenithRegex *rx = xenith_rx_right(pattern, pattern_length);
    if (rx) out[0] = xenith_rx_run(rx, text, length, 0, 0, NULL);
}
// The names of the groups. Those without one, and the whole match, have an empty name.
void xenith_host_regex_names(const unsigned char *pattern, int64_t pattern_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    XenithRegex *rx = xenith_rx_right(pattern, pattern_length);
    if (!rx) return;
    XenithList *names = xenith_list_new(rx->groups + 1, 16);
    if (xenith_error_pending()) return;
    for (int i = 0; i <= rx->groups; i++) xenith_put_text(names->data + i * 16, NULL, 0);
    xenith_set_descriptor(names, &xenith_text_elements);
    out[0] = (int64_t)(intptr_t)names;
    for (int i = 1; i <= rx->groups; i++) xenith_put_text(names->data + i * 16, rx->pattern + rx->names[i][0], rx->names[i][1] - rx->names[i][0]);
}
// Up to `limit` matches, or all for 0. Each is where it and its groups start and end, with -1
// for a group that isn't in it, one match after the other.
void xenith_host_regex_find(const unsigned char *pattern, int64_t pattern_length, const unsigned char *text, int64_t length, int64_t limit, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list;
    XenithRegex *rx = xenith_rx_right(pattern, pattern_length);
    if (!rx) return;
    if (length > INT32_MAX) { xenith_raise("the text is too long", "XEN300", "Regex Error"); return; }
    int64_t found[2 * (XENITH_REGEX_GROUPS + 1)], at = 0, last = -1, count = 0, room = 0; int32_t *places = NULL;
    for (int64_t matches = 0; (!limit || matches < limit) && xenith_rx_next(rx, text, length, &at, &last, rx->slot_count, found); matches++) {
        if (count + rx->slot_count > room) {
            room = room ? room * 2 : rx->slot_count;
            int32_t *grown = realloc(places, (size_t)room * sizeof(int32_t));
            if (!grown) { free(places); xenith_allocation_failure(); return; }
            places = grown;
        }
        for (int i = 0; i < rx->slot_count; i++) places[count++] = (int32_t)found[i];
    }
    XenithList *list = xenith_list_new(count, 4);
    if (!xenith_error_pending()) { if (count) memcpy(list->data, places, (size_t)count * sizeof(int32_t)); out[0] = (int64_t)(intptr_t)list; }
    free(places);
}
typedef struct { unsigned char *data; int64_t length, room; int failed; } XenithRxOutput;
static void xenith_rx_write(XenithRxOutput *output, const unsigned char *data, int64_t length) {
    if (output->failed || length <= 0) return;
    if (output->length + length > output->room) {
        int64_t room = (output->length + length) * 2;
        unsigned char *grown = realloc(output->data, (size_t)room);
        if (!grown) { output->failed = 1; return; }
        output->data = grown; output->room = room;
    }
    memcpy(output->data + output->length, data, (size_t)length); output->length += length;
}
// The group that `$1`, `$year` or `${year}` names at `at`, which moves behind it. -1 if it is
// something else, and -2 if there is no such group.
static int xenith_rx_reference(const XenithRegex *rx, const unsigned char *text, int64_t length, int64_t *at) {
    int64_t start = *at + 1; int braces = start < length && text[start] == '{';
    start += braces;
    int64_t end = start; int number = 0, digits = 1;
    while (end < length && xenith_rx_name_part(text[end], 0)) { digits = digits && text[end] >= '0' && text[end] <= '9'; if (digits && number <= XENITH_REGEX_GROUPS) number = number * 10 + text[end] - '0'; end++; }
    if (end == start || (braces && (end == length || text[end] != '}'))) return -1;
    *at = end + braces;
    if (digits) return number <= rx->groups ? number : -2;
    for (int i = 1; i <= rx->groups; i++) if (rx->names[i][1] - rx->names[i][0] == end - start && !memcmp(rx->pattern + rx->names[i][0], text + start, (size_t)(end - start))) return i;
    return -2;
}
void xenith_host_regex_replace(const unsigned char *pattern, int64_t pattern_length, const unsigned char *text, int64_t length, const unsigned char *with, int64_t with_length, int64_t *out) {
    out[0] = (int64_t)(intptr_t)xenith_empty_text; out[1] = 0;
    XenithRegex *rx = xenith_rx_right(pattern, pattern_length);
    if (!rx) return;
    // A wrong reference is an error also if nothing matches this time.
    for (int64_t i = 0; i < with_length;) {
        if (with[i] != '$') { i++; continue; }
        if (i + 1 < with_length && with[i + 1] == '$') { i += 2; continue; }
        int64_t before = i; int group = xenith_rx_reference(rx, with, with_length, &i);
        if (group == -1) i++;
        if (group == -2) { char message[160]; snprintf(message, sizeof(message), "the pattern has no group `%.*s`", (int)(i - before > 60 ? 60 : i - before), (const char *)with + before); xenith_raise(message, "XEN300", "Regex Error"); return; }
    }
    int64_t found[2 * (XENITH_REGEX_GROUPS + 1)], at = 0, last = -1, copied = 0; XenithRxOutput output = {0};
    while (!output.failed && xenith_rx_next(rx, text, length, &at, &last, rx->slot_count, found)) {
        xenith_rx_write(&output, text + copied, found[0] - copied);
        copied = found[1];
        for (int64_t i = 0; i < with_length;) {
            int64_t plain = i;
            while (i < with_length && with[i] != '$') i++;
            xenith_rx_write(&output, with + plain, i - plain);
            if (i == with_length) break;
            if (i + 1 < with_length && with[i + 1] == '$') { xenith_rx_write(&output, with + i, 1); i += 2; continue; }
            int group = xenith_rx_reference(rx, with, with_length, &i);
            if (group < 0) xenith_rx_write(&output, with + i++, 1);
            else if (found[group * 2] >= 0 && found[group * 2 + 1] >= 0) xenith_rx_write(&output, text + found[group * 2], found[group * 2 + 1] - found[group * 2]);
        }
    }
    xenith_rx_write(&output, text + copied, length - copied);
    if (output.failed) xenith_allocation_failure(); else xenith_host_text(out, output.data, output.length);
    free(output.data);
}
