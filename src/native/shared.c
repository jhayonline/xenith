// What the processes of `workers` share, for std::shared: a table of numbers, and a log of
// messages. It is made before they start, and one that is started again finds it as it was.

#define XENITH_SHARED_LOCKS 256
#define XENITH_SHARED_SETS (1 << 15)
#define XENITH_SHARED_WAYS 8
#define XENITH_SHARED_LOG ((int64_t)1 << 24)
#define XENITH_SHARED_MESSAGE ((int64_t)1 << 22)

typedef struct { uint64_t name[2]; int64_t value, until; } XenithSharedNumber;
// Each message in the log starts with this. `at` is where it is, so that a wrong position is noticed.
typedef struct { int64_t at, channel, length; } XenithSharedHead;
typedef struct {
    // The process that has each lock, or 0. The last one is for the log.
    int32_t locks[XENITH_SHARED_LOCKS + 1];
    unsigned char salt[16];
    // The log has what was written from `tail` to `head`. These only grow.
    int64_t tail, head;
    unsigned char waiting[1024];
    XenithSharedNumber numbers[XENITH_SHARED_SETS][XENITH_SHARED_WAYS];
    unsigned char log[XENITH_SHARED_LOG];
} XenithShared;
static XenithShared *xenith_shared;
// A pipe for each worker, with a byte in it when there are messages for one that waits.
static int (*xenith_shared_bells)[2];
static int64_t xenith_shared_bell_count, xenith_shared_self, xenith_shared_serial;

static int xenith_shared_bells_new(int64_t count) {
    int (*bells)[2] = calloc((size_t)count, sizeof(*bells)); if (!bells) return 0;
    for (int64_t i = 0; i < count; i++) {
        if (pipe(bells[i])) { while (i--) { close(bells[i][0]); close(bells[i][1]); } free(bells); return 0; }
        for (int j = 0; j < 2; j++) { fcntl(bells[i][j], F_SETFD, FD_CLOEXEC); fcntl(bells[i][j], F_SETFL, O_NONBLOCK); }
    }
    for (int64_t i = 0; i < xenith_shared_bell_count; i++) { close(xenith_shared_bells[i][0]); close(xenith_shared_bells[i][1]); }
    free(xenith_shared_bells); xenith_shared_bells = bells; xenith_shared_bell_count = count; xenith_shared_self = 0;
    return 1;
}
// Only the parts that are used take memory.
static int xenith_shared_open(void) {
    if (xenith_shared) return 1;
    int flags = MAP_SHARED | MAP_ANON;
#if defined(MAP_NORESERVE)
    flags |= MAP_NORESERVE;
#endif
    XenithShared *shared = mmap(NULL, sizeof(XenithShared), PROT_READ | PROT_WRITE, flags, -1, 0);
    if (shared == MAP_FAILED) return 0;
    if ((!xenith_shared_bell_count && !xenith_shared_bells_new(1)) || !xenith_random_fill(shared->salt, sizeof(shared->salt))) { munmap(shared, sizeof(XenithShared)); return 0; }
    xenith_shared = shared; return 1;
}
static int xenith_shared_ready(void) { if (xenith_shared_open()) return 1; xenith_raise("unable to share memory", "XEN300", "Shared Error"); return 0; }

// Called by the process that starts the workers, and in each of them.
static int xenith_shared_before(int64_t count) { return xenith_shared_open() && xenith_shared_bells_new(count); }
static void xenith_shared_in(int64_t number) { xenith_shared_self = number; }
// A worker that ended in the middle of something can't give its locks back.
static void xenith_shared_ended(pid_t pid) {
    for (int i = 0; i <= XENITH_SHARED_LOCKS; i++) { int32_t owner = (int32_t)pid; __atomic_compare_exchange_n(&xenith_shared->locks[i], &owner, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED); }
}

// Held only for a moment, and never while a task waits.
static void xenith_shared_lock(int number) {
    int32_t self = (int32_t)getpid();
    for (int tries = 0;; tries++) {
        int32_t nobody = 0;
        if (__atomic_compare_exchange_n(&xenith_shared->locks[number], &nobody, self, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return;
        if (tries > 100) { struct timespec moment = {0, 50000}; nanosleep(&moment, NULL); }
    }
}
static void xenith_shared_unlock(int number) { __atomic_store_n(&xenith_shared->locks[number], 0, __ATOMIC_RELEASE); }

// Nobody outside knows the salt, so nobody can choose names that push others out of the table.
static void xenith_shared_hash(const unsigned char *name, int64_t length, uint64_t *out) {
    unsigned char whole[32]; XenithSha256 hash; xenith_sha256_begin(&hash);
    xenith_sha256_add(&hash, xenith_shared->salt, sizeof(xenith_shared->salt)); xenith_sha256_add(&hash, name, (size_t)length); xenith_sha256_end(&hash, whole);
    memcpy(out, whole, 16);
}
static XenithSharedNumber *xenith_shared_find(XenithSharedNumber *set, const uint64_t *name, int64_t now) {
    for (int i = 0; i < XENITH_SHARED_WAYS; i++) if (set[i].until > now && set[i].name[0] == name[0] && set[i].name[1] == name[1]) return set + i;
    return NULL;
}
void xenith_host_shared_get(const unsigned char *text, int64_t length, int64_t *out) {
    out[0] = 0; if (!xenith_shared_ready()) return;
    uint64_t name[2]; xenith_shared_hash(text, length, name); int set = (int)(name[0] % XENITH_SHARED_SETS), lock = set % XENITH_SHARED_LOCKS;
    xenith_shared_lock(lock);
    XenithSharedNumber *found = xenith_shared_find(xenith_shared->numbers[set], name, xenith_now()); if (found) out[0] = found->value;
    xenith_shared_unlock(lock);
}
void xenith_host_shared_replace(const unsigned char *text, int64_t length, int64_t expected, int64_t value, int64_t keep, int64_t *out) {
    out[0] = 0; if (!xenith_shared_ready()) return;
    uint64_t name[2]; xenith_shared_hash(text, length, name); int set = (int)(name[0] % XENITH_SHARED_SETS), lock = set % XENITH_SHARED_LOCKS;
    XenithSharedNumber *numbers = xenith_shared->numbers[set];
    xenith_shared_lock(lock);
    int64_t now = xenith_now(); XenithSharedNumber *found = xenith_shared_find(numbers, name, now);
    if ((found ? found->value : 0) == expected) {
        out[0] = 1;
        // Without a free place, the one that would be forgotten first makes room.
        if (!found) { found = numbers; for (int i = 1; i < XENITH_SHARED_WAYS; i++) if (numbers[i].until < found->until) found = numbers + i; }
        // `until` is last, so that nobody finds half a number if this process ends here.
        __atomic_store_n(&found->until, 0, __ATOMIC_SEQ_CST);
        found->name[0] = name[0]; found->name[1] = name[1]; found->value = value;
        __atomic_store_n(&found->until, keep > 0 ? xenith_deadline(keep) : 0, __ATOMIC_SEQ_CST);
    }
    xenith_shared_unlock(lock);
}
void xenith_host_shared_serial(int64_t *out) { out[0] = ++xenith_shared_serial; }

static void xenith_shared_put(int64_t at, const void *data, int64_t length) {
    int64_t start = at % XENITH_SHARED_LOG, first = XENITH_SHARED_LOG - start; if (first > length) first = length;
    if (first) memcpy(xenith_shared->log + start, data, (size_t)first);
    if (length > first) memcpy(xenith_shared->log, (const char *)data + first, (size_t)(length - first));
}
static void xenith_shared_take(int64_t at, void *data, int64_t length) {
    int64_t start = at % XENITH_SHARED_LOG, first = XENITH_SHARED_LOG - start; if (first > length) first = length;
    if (first) memcpy(data, xenith_shared->log + start, (size_t)first);
    if (length > first) memcpy((char *)data + first, xenith_shared->log, (size_t)(length - first));
}
static int64_t xenith_shared_size(const XenithSharedHead *head) { return (int64_t)sizeof(*head) + (head->channel + head->length + 7) / 8 * 8; }
void xenith_host_shared_publish(const unsigned char *channel, int64_t channel_length, void *raw) {
    XenithList *data = raw; if (!xenith_shared_ready()) return;
    if (channel_length + data->length > XENITH_SHARED_MESSAGE) { xenith_raise("a message to other workers can have up to 4 MB", "XEN300", "Shared Error"); return; }
    XenithShared *shared = xenith_shared; unsigned char waiting[1024];
    xenith_shared_lock(XENITH_SHARED_LOCKS);
    XenithSharedHead head = {shared->head, channel_length, data->length}; int64_t end = head.at + xenith_shared_size(&head), tail = shared->tail;
    // The oldest ones make room. `tail` moves before they are written over, and `head` after
    // all is written, so the log is whole even if this process ends in between.
    while (end - tail > XENITH_SHARED_LOG) { XenithSharedHead old; xenith_shared_take(tail, &old, sizeof(old)); tail += xenith_shared_size(&old); }
    __atomic_store_n(&shared->tail, tail, __ATOMIC_SEQ_CST);
    xenith_shared_put(head.at, &head, sizeof(head)); xenith_shared_put(head.at + (int64_t)sizeof(head), channel, channel_length);
    xenith_shared_put(head.at + (int64_t)sizeof(head) + channel_length, data->data, data->length);
    __atomic_store_n(&shared->head, end, __ATOMIC_SEQ_CST);
    memcpy(waiting, shared->waiting, (size_t)xenith_shared_bell_count); memset(shared->waiting, 0, (size_t)xenith_shared_bell_count);
    xenith_shared_unlock(XENITH_SHARED_LOCKS);
    for (int64_t i = 0; i < xenith_shared_bell_count; i++) if (waiting[i]) (void)!write(xenith_shared_bells[i][1], "", 1);
}
void xenith_host_shared_position(int64_t *out) {
    out[0] = 0; if (!xenith_shared_ready()) return;
    xenith_shared_lock(XENITH_SHARED_LOCKS); out[0] = xenith_shared->head; xenith_shared_unlock(XENITH_SHARED_LOCKS);
}
void xenith_host_shared_next(const unsigned char *channel, int64_t channel_length, int64_t position, int64_t *out) {
    out[0] = (int64_t)(intptr_t)&xenith_error_list; out[1] = position; if (!xenith_shared_ready()) return;
    XenithShared *shared = xenith_shared; xenith_breathe();
    for (;;) {
        const char *problem = NULL; XenithList *found = NULL;
        xenith_shared_lock(XENITH_SHARED_LOCKS);
        while (position != shared->head) {
            XenithSharedHead head;
            if (position < 0 || position > shared->head) { problem = "this is not a position in the messages"; break; }
            if (position < shared->tail) { problem = "messages were lost, because there were too many to keep"; break; }
            xenith_shared_take(position, &head, sizeof(head));
            if (head.at != position) { problem = "this is not a position in the messages"; break; }
            int64_t start = position + (int64_t)sizeof(head); position += xenith_shared_size(&head);
            int same = head.channel == channel_length;
            for (int64_t i = 0; same && i < channel_length; i++) same = shared->log[(start + i) % XENITH_SHARED_LOG] == channel[i];
            if (!same) continue;
            found = xenith_list_new(head.length, 1);
            if (!xenith_error_pending()) xenith_shared_take(start + channel_length, found->data, head.length);
            break;
        }
        // Set under the lock, so that no message can come between looking and waiting.
        if (!problem && !found) shared->waiting[xenith_shared_self] = 1;
        xenith_shared_unlock(XENITH_SHARED_LOCKS);
        if (problem) { xenith_raise(problem, "XEN300", "Shared Error"); return; }
        if (found) { out[0] = (int64_t)(intptr_t)found; out[1] = position; return; }
        int bell = xenith_shared_bells[xenith_shared_self][0]; xenith_wait_socket(bell, 0, -1);
        char bytes[64]; ssize_t count, rang = 0; while ((count = read(bell, bytes, sizeof(bytes))) > 0) rang = 1;
        // It may have rung for another task here that hasn't heard it yet, and never would now.
        if (rang) xenith_wake_socket(bell, 1, 0, 1);
    }
}
