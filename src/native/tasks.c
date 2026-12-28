// Tasks, the network and TLS. Part of the runtime: `runtime.rs` puts this file between its
// own two halves.
//
// A task is a function with a stack of its own. Only one runs at any time, so nothing here
// or in the program needs a lock. A task gives way when it has to wait: for a connection, a
// clock, a database, another program or another task. The others run in the meantime, and
// when none can, the program sleeps until something happens.
//
// Work that can only be waited for by blocking runs on a helper thread. It never touches
// the runtime.

struct XenithTask {
    // Where its registers are, on its own stack, while another task runs.
    void *stack_pointer;
    char *stack;
    int64_t id, code, environment;
    // In the line of those that can run, or in a list of those that wait for something.
    XenithTask *next;
    // All tasks.
    XenithTask *before, *after;
    // Those that wait until this one is over.
    XenithTask *watchers;
    // What it waits for: a socket and the direction, and until when. `timer` is one more than
    // its place in `xenith_timers`, or 0.
    int fd, writes; int64_t deadline; int64_t timer;
    // How the wait ended: 1 for what it waited for, 0 for the time, -1 if the socket was closed.
    int woken;
    XenithError error; const XenithErrorSite *site, *raised_at;
    // Where the result of an `async` function goes. What the task runs holds it.
    struct XenithPromise *promise;
#if XENITH_ASAN
    void *fake_stack; const void *bottom; size_t size;
#endif
};

static XenithTask xenith_main_task = {.fd = -1};
static XenithTask *xenith_task = &xenith_main_task;
static XenithTask *xenith_ready_first, *xenith_ready_last;
// Over, but it could not free the stack it was on.
static XenithTask *xenith_over;
#if XENITH_ASAN
static XenithTask *xenith_left;
#endif
static int64_t xenith_task_count, xenith_next_task = 1;
static unsigned xenith_turns, xenith_without_waiting;

static int64_t xenith_now(void) { struct timespec now; clock_gettime(CLOCK_MONOTONIC, &now); return (int64_t)now.tv_sec * 1000000000 + now.tv_nsec; }
static int64_t xenith_deadline(int64_t milliseconds) { int64_t deadline; return __builtin_mul_overflow(milliseconds, 1000000, &deadline) || __builtin_add_overflow(deadline, xenith_now(), &deadline) ? INT64_MAX : deadline; }
static void xenith_ignore_signal(int signal) {}
static void xenith_fatal(const char *message) { fflush(stdout); fprintf(stderr, "Xenith error: %s\n", message); exit(1); }

// Switching saves what a function has to keep for its caller, and nothing else.
#define XENITH_TEXT_OF(name) #name
#define XENITH_LABEL(prefix, name) XENITH_TEXT_OF(prefix) name
#define XENITH_SYMBOL(prefix) XENITH_LABEL(prefix, "xenith_switch_stacks")
#define XENITH_SWITCH XENITH_SYMBOL(__USER_LABEL_PREFIX__)
#if defined(__APPLE__)
#define XENITH_HIDDEN ".private_extern " XENITH_SWITCH "\n"
#else
#define XENITH_HIDDEN ".hidden " XENITH_SWITCH "\n.type " XENITH_SWITCH ", %function\n"
#endif
#if defined(__aarch64__)
#define XENITH_HAS_TASKS 1
__asm__(
    ".text\n.p2align 2\n.globl " XENITH_SWITCH "\n" XENITH_HIDDEN XENITH_SWITCH ":\n"
    "sub sp, sp, #160\n"
    "stp x19, x20, [sp, #0]\nstp x21, x22, [sp, #16]\nstp x23, x24, [sp, #32]\n"
    "stp x25, x26, [sp, #48]\nstp x27, x28, [sp, #64]\nstp x29, x30, [sp, #80]\n"
    "stp d8, d9, [sp, #96]\nstp d10, d11, [sp, #112]\nstp d12, d13, [sp, #128]\nstp d14, d15, [sp, #144]\n"
    "mov x9, sp\nstr x9, [x0]\nmov sp, x1\n"
    "ldp x19, x20, [sp, #0]\nldp x21, x22, [sp, #16]\nldp x23, x24, [sp, #32]\n"
    "ldp x25, x26, [sp, #48]\nldp x27, x28, [sp, #64]\nldp x29, x30, [sp, #80]\n"
    "ldp d8, d9, [sp, #96]\nldp d10, d11, [sp, #112]\nldp d12, d13, [sp, #128]\nldp d14, d15, [sp, #144]\n"
    "add sp, sp, #160\nret\n");
static void *xenith_first_frame(char *top, void (*start)(void)) { uint64_t *frame = (uint64_t *)(top - 160); memset(frame, 0, 160); frame[11] = (uint64_t)(uintptr_t)start; return frame; }
#elif defined(__x86_64__)
#define XENITH_HAS_TASKS 1
__asm__(
    ".text\n.p2align 4\n.globl " XENITH_SWITCH "\n" XENITH_HIDDEN XENITH_SWITCH ":\n"
    "pushq %rbp\npushq %rbx\npushq %r12\npushq %r13\npushq %r14\npushq %r15\n"
    "subq $8, %rsp\nstmxcsr (%rsp)\nfnstcw 4(%rsp)\n"
    "movq %rsp, (%rdi)\nmovq %rsi, %rsp\n"
    "ldmxcsr (%rsp)\nfldcw 4(%rsp)\naddq $8, %rsp\n"
    "popq %r15\npopq %r14\npopq %r13\npopq %r12\npopq %rbx\npopq %rbp\nretq\n");
// The function starts as if it had been called: with 8 bytes below a multiple of 16.
static void *xenith_first_frame(char *top, void (*start)(void)) { uint64_t *frame = (uint64_t *)(top - 80); memset(frame, 0, 80); __asm__("stmxcsr (%0)\nfnstcw 4(%0)" : : "r"(frame) : "memory"); frame[7] = (uint64_t)(uintptr_t)start; return frame; }
#else
#define XENITH_HAS_TASKS 0
static void *xenith_first_frame(char *top, void (*start)(void)) { return NULL; }
#endif
#if XENITH_HAS_TASKS
void xenith_switch_stacks(void **from, void *to);
#else
static void xenith_switch_stacks(void **from, void *to) {}
#endif

// Room for one, and a page below it that can't be used, so that a stack that is too deep
// stops the program instead of writing over something else. Only what is used takes memory.
#define XENITH_STACK_SIZE ((size_t)1 << 20)
#define XENITH_SPARE_STACKS 256
static char *xenith_spare_stacks[XENITH_SPARE_STACKS];
static int xenith_spare_count;
static char *xenith_stack_new(void) {
    if (xenith_spare_count) {
        char *spare = xenith_spare_stacks[--xenith_spare_count];
#if XENITH_ASAN
        // The last function on it never returned, so its variables are still marked.
        __asan_unpoison_memory_region(spare, XENITH_STACK_SIZE);
#endif
        return spare;
    }
    int flags = MAP_PRIVATE | MAP_ANON;
#if defined(MAP_NORESERVE)
    flags |= MAP_NORESERVE;
#endif
    char *stack = mmap(NULL, XENITH_STACK_SIZE, PROT_READ | PROT_WRITE, flags, -1, 0);
    if (stack == MAP_FAILED) return NULL;
    mprotect(stack, (size_t)sysconf(_SC_PAGESIZE), PROT_NONE);
    return stack;
}
static void xenith_stack_free(char *stack) { if (xenith_spare_count < XENITH_SPARE_STACKS) xenith_spare_stacks[xenith_spare_count++] = stack; else munmap(stack, XENITH_STACK_SIZE); }

// --- Who runs ---

// First come, first served.
static void xenith_wait_in(XenithTask **line) { while (*line) line = &(*line)->next; xenith_task->next = NULL; *line = xenith_task; }
static void xenith_make_ready(XenithTask *task) { task->next = NULL; if (xenith_ready_last) xenith_ready_last->next = task; else xenith_ready_first = task; xenith_ready_last = task; }

// Runs at the start of every turn: of a task that goes on, and of a new one.
static void xenith_turn_starts(void) {
#if XENITH_ASAN
    XenithTask *left = xenith_left; const void *bottom; size_t size;
    __sanitizer_finish_switch_fiber(xenith_task->fake_stack, &bottom, &size);
    if (left == &xenith_main_task) { left->bottom = bottom; left->size = size; }
#endif
    XenithTask *over = xenith_over;
    if (over) { xenith_over = NULL; xenith_stack_free(over->stack); free(over); }
}
static void xenith_switch_to(XenithTask *next) {
    XenithTask *self = xenith_task;
    if (next == self) return;
    self->error = xenith_error; self->site = xenith_error_site; self->raised_at = xenith_raised_at;
    xenith_error = next->error; xenith_error_site = next->site; xenith_raised_at = next->raised_at;
    xenith_task = next;
#if XENITH_ASAN
    xenith_left = self;
    __sanitizer_start_switch_fiber(xenith_over == self ? NULL : &self->fake_stack, next->bottom, next->size);
#endif
    xenith_switch_stacks(&self->stack_pointer, next->stack_pointer);
    xenith_turn_starts();
}

// The tasks that wait until some time, the first to wake at the top of a heap.
static XenithTask **xenith_timers;
static int64_t xenith_timer_count, xenith_timer_room;
static void xenith_timer_put(int64_t at, XenithTask *task) { xenith_timers[at] = task; task->timer = at + 1; }
static void xenith_timer_settle(int64_t at, XenithTask *task) {
    for (; at && xenith_timers[(at - 1) / 2]->deadline > task->deadline; at = (at - 1) / 2) xenith_timer_put(at, xenith_timers[(at - 1) / 2]);
    for (int64_t child; (child = at * 2 + 1) < xenith_timer_count; at = child) {
        if (child + 1 < xenith_timer_count && xenith_timers[child + 1]->deadline < xenith_timers[child]->deadline) child++;
        if (xenith_timers[child]->deadline >= task->deadline) break;
        xenith_timer_put(at, xenith_timers[child]);
    }
    xenith_timer_put(at, task);
}
static void xenith_timer_add(XenithTask *task, int64_t deadline) {
    if (xenith_timer_count == xenith_timer_room) {
        int64_t room = xenith_timer_room ? xenith_timer_room * 2 : 64;
        XenithTask **timers = realloc(xenith_timers, (size_t)room * sizeof(*timers));
        if (!timers) xenith_fatal("no memory left for a task that waits");
        xenith_timers = timers; xenith_timer_room = room;
    }
    task->deadline = deadline;
    xenith_timer_settle(xenith_timer_count++, task);
}
static void xenith_timer_remove(XenithTask *task) {
    if (!task->timer) return;
    int64_t at = task->timer - 1; task->timer = 0;
    XenithTask *last = xenith_timers[--xenith_timer_count];
    if (last != task) xenith_timer_settle(at, last);
}

// The tasks that wait for each socket, by its number.
static XenithTask **xenith_sockets;
static int xenith_socket_room;
static int64_t xenith_socket_waits;
static void xenith_wake(XenithTask *task, int why) {
    xenith_timer_remove(task);
    if (task->fd >= 0) {
        XenithTask **place = &xenith_sockets[task->fd];
        while (*place != task) place = &(*place)->next;
        *place = task->next; task->fd = -1; xenith_socket_waits--;
    }
    task->woken = why;
    xenith_make_ready(task);
}
static void xenith_wake_socket(int fd, int reads, int writes, int why) {
    if (fd >= xenith_socket_room) return;
    for (XenithTask *task = xenith_sockets[fd], *next; task; task = next) { next = task->next; if (task->writes ? writes : reads) xenith_wake(task, why); }
}

// Asks the system to say, once, when a socket can be read or written. 0 if it can't say.
static int xenith_events = -1, xenith_helper_done[2] = {-1, -1};
#if defined(__linux__)
static int xenith_events_open(void) { return epoll_create1(EPOLL_CLOEXEC); }
static int xenith_events_ask(int fd) {
    struct epoll_event event; memset(&event, 0, sizeof(event)); event.events = EPOLLONESHOT; event.data.fd = fd;
    for (XenithTask *task = xenith_sockets[fd]; task; task = task->next) event.events |= task->writes ? EPOLLOUT : EPOLLIN | EPOLLRDHUP;
    return !epoll_ctl(xenith_events, EPOLL_CTL_MOD, fd, &event) || (errno == ENOENT && !epoll_ctl(xenith_events, EPOLL_CTL_ADD, fd, &event));
}
static int xenith_events_always(int fd) { struct epoll_event event; memset(&event, 0, sizeof(event)); event.events = EPOLLIN; event.data.fd = fd; return !epoll_ctl(xenith_events, EPOLL_CTL_ADD, fd, &event); }
#else
static int xenith_events_open(void) { int fd = kqueue(); if (fd >= 0) fcntl(fd, F_SETFD, FD_CLOEXEC); return fd; }
static int xenith_events_change(int fd, int filter, int flags) { struct kevent change; EV_SET(&change, (uintptr_t)fd, filter, flags, 0, 0, NULL); int result; do { result = kevent(xenith_events, &change, 1, NULL, 0, NULL); } while (result < 0 && errno == EINTR); return result >= 0; }
// These go along with the next look at what happened, instead of in a call of their own. The
// socket may be closed by then, and its number may be another one's. That only gives an event
// for which nobody waits.
#define XENITH_CHANGES 256
static struct kevent xenith_changes[XENITH_CHANGES];
static int xenith_change_count;
static int xenith_events_ask(int fd) {
    int filter = xenith_task->writes ? EVFILT_WRITE : EVFILT_READ;
    if (xenith_change_count == XENITH_CHANGES) return xenith_events_change(fd, filter, EV_ADD | EV_ONESHOT);
    EV_SET(&xenith_changes[xenith_change_count++], (uintptr_t)fd, filter, EV_ADD | EV_ONESHOT, 0, 0, NULL);
    return 1;
}
static int xenith_events_always(int fd) { return xenith_events_change(fd, EVFILT_READ, EV_ADD); }
#endif
static int xenith_events_ready(void) { if (xenith_events < 0) xenith_events = xenith_events_open(); return xenith_events >= 0; }

// Work for the helper threads. Each piece is on the stack of the task that waits for it.
typedef struct XenithJob { void (*run)(void *); void *argument; XenithTask *task; struct XenithJob *next; int error; } XenithJob;
#define XENITH_HELPERS 16
static pthread_mutex_t xenith_job_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t xenith_job_added = PTHREAD_COND_INITIALIZER;
static XenithJob *xenith_jobs_first, *xenith_jobs_last, *xenith_jobs_done;
static int xenith_helpers, xenith_helpers_idle;
static int64_t xenith_jobs_running;
static void *xenith_helper(void *unused) {
    pthread_mutex_lock(&xenith_job_lock);
    for (;;) {
        while (!xenith_jobs_first) { xenith_helpers_idle++; pthread_cond_wait(&xenith_job_added, &xenith_job_lock); xenith_helpers_idle--; }
        XenithJob *job = xenith_jobs_first; xenith_jobs_first = job->next; if (!xenith_jobs_first) xenith_jobs_last = NULL;
        pthread_mutex_unlock(&xenith_job_lock);
        errno = 0; job->run(job->argument); job->error = errno;
        pthread_mutex_lock(&xenith_job_lock);
        int first = !xenith_jobs_done;
        job->next = xenith_jobs_done; xenith_jobs_done = job;
        if (first) while (write(xenith_helper_done[1], "", 1) < 0 && errno == EINTR) {}
    }
    return NULL;
}
static void xenith_jobs_collect(void) {
    char bytes[64]; while (read(xenith_helper_done[0], bytes, sizeof(bytes)) == (ssize_t)sizeof(bytes)) {}
    pthread_mutex_lock(&xenith_job_lock); XenithJob *job = xenith_jobs_done; xenith_jobs_done = NULL; pthread_mutex_unlock(&xenith_job_lock);
    for (XenithJob *next; job; job = next) { next = job->next; xenith_jobs_running--; xenith_wake(job->task, 1); }
}

// Wakes the tasks whose wait is over. If none can run, sleeps until one can.
static void xenith_events_take(int sleeps) {
    int64_t wait = 0;
    if (sleeps) {
        wait = -1;
        if (xenith_timer_count) { wait = xenith_timers[0]->deadline - xenith_now(); if (wait < 0) wait = 0; }
        else if (!xenith_socket_waits && !xenith_jobs_running) xenith_fatal("every task waits for another one to end");
    }
    if (xenith_socket_waits || xenith_jobs_running) {
#if defined(__linux__)
        struct epoll_event events[256];
        int64_t milliseconds = wait < 0 ? -1 : wait / 1000000 + (wait % 1000000 != 0);
        int count = epoll_wait(xenith_events, events, 256, milliseconds > INT32_MAX ? INT32_MAX : (int)milliseconds);
        for (int i = 0; i < count; i++) {
            int fd = events[i].data.fd, broken = (events[i].events & (EPOLLERR | EPOLLHUP)) != 0;
            if (fd == xenith_helper_done[0]) { xenith_jobs_collect(); continue; }
            xenith_wake_socket(fd, broken || events[i].events & (EPOLLIN | EPOLLRDHUP), broken || events[i].events & EPOLLOUT, 1);
            if (fd < xenith_socket_room && xenith_sockets[fd] && !xenith_events_ask(fd)) xenith_wake_socket(fd, 1, 1, 1);
        }
#else
        // As many as there are changes, so that there is room to say what is wrong with each.
        struct kevent events[XENITH_CHANGES];
        struct timespec limit = {wait / 1000000000, wait % 1000000000};
        int count = kevent(xenith_events, xenith_changes, xenith_change_count, events, XENITH_CHANGES, wait < 0 ? NULL : &limit);
        // An interrupted call has taken the changes too.
        xenith_change_count = 0;
        for (int i = 0; i < count; i++) {
            int fd = (int)events[i].ident;
            if (fd == xenith_helper_done[0]) xenith_jobs_collect(); else if (events[i].flags & EV_ERROR) xenith_wake_socket(fd, events[i].filter == EVFILT_READ, events[i].filter == EVFILT_WRITE, 1); else xenith_wake_socket(fd, events[i].filter == EVFILT_READ, events[i].filter == EVFILT_WRITE, 1);
        }
#endif
    } else if (wait > 0) {
        struct timespec limit = {wait / 1000000000, wait % 1000000000}; nanosleep(&limit, NULL);
    }
    if (xenith_timer_count) { int64_t now = xenith_now(); while (xenith_timer_count && xenith_timers[0]->deadline <= now) xenith_wake(xenith_timers[0], 0); }
}
// Lets the next task run. This one must be in the line, or in a list from which something
// will wake it.
static void xenith_give_way(void) {
    xenith_without_waiting = 0;
    if (++xenith_turns % 64 == 0) xenith_events_take(0);
    while (!xenith_ready_first) xenith_events_take(1);
    XenithTask *next = xenith_ready_first;
    xenith_ready_first = next->next; if (!xenith_ready_first) xenith_ready_last = NULL;
    next->next = NULL;
    xenith_switch_to(next);
}
// A task that always finds something to read never waits. This lets others run anyway.
static void xenith_breathe(void) { if (xenith_task_count && ++xenith_without_waiting >= 32) { xenith_make_ready(xenith_task); xenith_give_way(); } }

// Waits until a socket can be read or written: 1 if it can, 0 if the time is over first, -1
// if another task closed it. The time is in milliseconds, and -1 is forever.
static int xenith_wait_socket(int fd, int writes, int64_t milliseconds) {
    if (!xenith_task_count || !xenith_events_ready()) {
        int64_t deadline = milliseconds < 0 ? INT64_MAX : xenith_deadline(milliseconds);
        for (;;) {
            int64_t left = milliseconds < 0 ? -1 : (deadline - xenith_now() + 999999) / 1000000;
            if (milliseconds >= 0 && left < 0) left = 0;
            struct pollfd one = {fd, writes ? POLLOUT : POLLIN, 0};
            int count = poll(&one, 1, left > INT32_MAX ? INT32_MAX : (int)left);
            if (count > 0) return 1;
            if (count == 0 && left <= INT32_MAX) return 0;
            if (count < 0 && errno != EINTR) return 1;
        }
    }
    if (fd < 0) return 1;
    if (fd >= xenith_socket_room) {
        int room = xenith_socket_room ? xenith_socket_room : 64; while (room <= fd) room *= 2;
        XenithTask **sockets = realloc(xenith_sockets, (size_t)room * sizeof(*sockets));
        if (!sockets) xenith_fatal("no memory left for a task that waits");
        memset(sockets + xenith_socket_room, 0, (size_t)(room - xenith_socket_room) * sizeof(*sockets));
        xenith_sockets = sockets; xenith_socket_room = room;
    }
    XenithTask *self = xenith_task;
    self->fd = fd; self->writes = writes; self->next = xenith_sockets[fd]; xenith_sockets[fd] = self; xenith_socket_waits++;
    if (!xenith_events_ask(fd)) { xenith_sockets[fd] = self->next; self->fd = -1; xenith_socket_waits--; return 1; }
    if (milliseconds >= 0) xenith_timer_add(self, xenith_deadline(milliseconds));
    xenith_give_way();
    return self->woken;
}
static void xenith_sleep(int64_t milliseconds) { xenith_timer_add(xenith_task, xenith_deadline(milliseconds)); xenith_give_way(); }

// Runs something that blocks. Other tasks go on if there are any. `run` must not use the
// runtime. Leaves `errno` as `run` left it.
static void xenith_blocking(void (*run)(void *), void *argument) {
    if (!xenith_task_count || !xenith_events_ready()) { run(argument); return; }
    if (xenith_helper_done[0] < 0) {
        int ends[2]; if (pipe(ends)) { run(argument); return; }
        for (int i = 0; i < 2; i++) { fcntl(ends[i], F_SETFD, FD_CLOEXEC); fcntl(ends[i], F_SETFL, O_NONBLOCK); }
        if (!xenith_events_always(ends[0])) { close(ends[0]); close(ends[1]); run(argument); return; }
        xenith_helper_done[0] = ends[0]; xenith_helper_done[1] = ends[1];
    }
    XenithJob job = {run, argument, xenith_task, NULL, 0};
    pthread_mutex_lock(&xenith_job_lock);
    if (!xenith_helpers_idle && xenith_helpers < XENITH_HELPERS) {
        // Signals are for the thread that runs the program.
        sigset_t all, before; sigfillset(&all); pthread_sigmask(SIG_SETMASK, &all, &before);
        pthread_t thread; if (!pthread_create(&thread, NULL, xenith_helper, NULL)) { pthread_detach(thread); xenith_helpers++; }
        pthread_sigmask(SIG_SETMASK, &before, NULL);
    }
    if (!xenith_helpers) { pthread_mutex_unlock(&xenith_job_lock); run(argument); return; }
    if (xenith_jobs_last) xenith_jobs_last->next = &job; else xenith_jobs_first = &job;
    xenith_jobs_last = &job; xenith_jobs_running++;
    pthread_cond_signal(&xenith_job_added); pthread_mutex_unlock(&xenith_job_lock);
    xenith_give_way();
    errno = job.error;
}

// What a program has of an `async` function that it called: a `Task<T>`. The code generator
// writes the result to `value`, and the descriptor of the block tells what that holds.
typedef struct XenithPromise {
    XenithTask *task;
    int64_t state;
    // Of an error: whether someone waited for it, and what `xenith_error` had.
    int64_t seen, message_length, code_length, name_length;
    unsigned char *texts; const XenithErrorSite *raised_at;
    _Alignas(16) unsigned char value[];
} XenithPromise;
enum { XENITH_STARTED = 0, XENITH_FINISHED = 1, XENITH_FAILED = 2 };
_Static_assert(offsetof(XenithPromise, value) == 64, "codegen.rs knows this offset");

void *xenith_promise_new(int64_t size, const XenithDescriptor *descriptor) {
    void *raw = xenith_rc_alloc((int64_t)sizeof(XenithPromise) + size);
    if (!raw) { xenith_allocation_failure(); return NULL; }
    XenithRcHeader *header = (XenithRcHeader *)raw - 1; header->kind = XENITH_PROMISE; header->descriptor = descriptor;
    return raw;
}
void xenith_host_task_spawn(int64_t code, int64_t environment, int64_t *out);
void xenith_promise_run(void *raw, int64_t code, int64_t environment) {
    int64_t id = 0;
    if (!raw || xenith_error_pending()) return;
    xenith_host_task_spawn(code, environment, &id);
    if (!id) return;
    // The newest task comes first.
    XenithPromise *promise = raw; promise->task = xenith_main_task.after; promise->task->promise = promise;
}
void xenith_promise_finish(void *raw) { ((XenithPromise *)raw)->state = XENITH_FINISHED; }
// Keeps the error that ended a task until someone waits for it.
static void xenith_promise_fail(XenithPromise *promise) {
    promise->state = XENITH_FAILED; promise->raised_at = xenith_raised_at;
    promise->message_length = xenith_error.message_len; promise->code_length = xenith_error.code_len; promise->name_length = xenith_error.name_len;
    promise->texts = malloc((size_t)(promise->message_length + promise->code_length + promise->name_length) + 1);
    if (!promise->texts) xenith_error_abort_if_pending();
    memcpy(promise->texts, xenith_error.message, (size_t)promise->message_length);
    memcpy(promise->texts + promise->message_length, xenith_error.code, (size_t)promise->code_length);
    memcpy(promise->texts + promise->message_length + promise->code_length, xenith_error.name, (size_t)promise->name_length);
    xenith_error_clear();
}
static void xenith_promise_raise(XenithPromise *promise) {
    const XenithErrorSite *site = xenith_error_site;
    const unsigned char *code = promise->texts + promise->message_length;
    xenith_error_site = promise->raised_at;
    xenith_error_raise(promise->texts, promise->message_length, code, promise->code_length, code + promise->code_length, promise->name_length);
    xenith_error_site = site;
}
// Waits until there is a result, and gives its place. The caller holds the block.
void *xenith_promise_wait(void *raw) {
    XenithPromise *promise = raw;
    if (!promise) return xenith_error_slot;
    if (xenith_error_pending()) return promise->value;
    if (promise->state == XENITH_STARTED) {
        if (!promise->task || promise->task == xenith_task) { xenith_raise("a task can't wait until it is over itself", "XEN300", "Task Error"); return promise->value; }
        xenith_wait_in(&promise->task->watchers);
        xenith_give_way();
    }
    if (promise->state == XENITH_FAILED) { promise->seen = 1; xenith_promise_raise(promise); }
    return promise->value;
}
// An error that nobody waited for is reported, and the program goes on.
static void xenith_promise_free(void *raw, const XenithDescriptor *descriptor) {
    XenithPromise *promise = raw;
    if (promise->state == XENITH_FINISHED) xenith_release_value(descriptor, promise->value);
    if (promise->state != XENITH_FAILED) return;
    if (!promise->seen) {
        XenithError current = xenith_error; const XenithErrorSite *raised_at = xenith_raised_at;
        xenith_error = (XenithError){1, promise->texts, promise->message_length, promise->texts + promise->message_length, promise->code_length, promise->texts + promise->message_length + promise->code_length, promise->name_length};
        xenith_raised_at = promise->raised_at;
        fflush(stdout); xenith_error_report();
        xenith_error = current; xenith_raised_at = raised_at;
    }
    free(promise->texts);
}

static void xenith_task_starts(void) {
    xenith_turn_starts();
    XenithTask *self = xenith_task;
    ((int8_t (*)(int64_t))(intptr_t)self->code)(self->environment);
    if (xenith_error_pending() && self->promise) xenith_promise_fail(self->promise);
    xenith_error_abort_if_pending();
    if (self->promise) self->promise->task = NULL;
    xenith_release((void *)(intptr_t)self->environment);
    for (XenithTask *task = self->watchers, *next; task; task = next) { next = task->next; xenith_make_ready(task); }
    self->before->after = self->after; if (self->after) self->after->before = self->before;
    xenith_task_count--;
    // From here on another task may be the only one left, so this doesn't return.
    if (++xenith_turns % 64 == 0) xenith_events_take(0);
    while (!xenith_ready_first) xenith_events_take(1);
    XenithTask *next = xenith_ready_first;
    xenith_ready_first = next->next; if (!xenith_ready_first) xenith_ready_last = NULL;
    next->next = NULL; xenith_over = self; xenith_without_waiting = 0;
    xenith_switch_to(next);
}
void xenith_host_task_spawn(int64_t code, int64_t environment, int64_t *out) {
    out[0] = 0;
    if (!XENITH_HAS_TASKS) { xenith_raise("tasks are not available for this processor", "XEN300", "Task Error"); return; }
    XenithTask *task = calloc(1, sizeof(XenithTask)); char *stack = task ? xenith_stack_new() : NULL;
    if (!stack) { free(task); xenith_raise("unable to start another task", "XEN300", "Task Error"); return; }
    xenith_retain((void *)(intptr_t)environment);
    task->stack = stack; task->stack_pointer = xenith_first_frame(stack + XENITH_STACK_SIZE, xenith_task_starts);
    task->code = code; task->environment = environment; task->id = xenith_next_task++; task->fd = -1;
    task->site = task->raised_at = &xenith_unknown_site;
#if XENITH_ASAN
    task->bottom = stack; task->size = XENITH_STACK_SIZE;
#endif
    task->before = &xenith_main_task; task->after = xenith_main_task.after;
    if (task->after) task->after->before = task;
    xenith_main_task.after = task; xenith_task_count++;
    xenith_make_ready(task);
    out[0] = task->id;
}
void xenith_host_task_wait(int64_t id) {
    XenithTask *task = xenith_main_task.after; while (task && task->id != id) task = task->after;
    if (task == xenith_task) { xenith_raise("a task can't wait until it is over itself", "XEN300", "Task Error"); return; }
    if (!task) return;
    xenith_wait_in(&task->watchers);
    xenith_give_way();
}
void xenith_host_task_wait_all(void) {
    if (xenith_task != &xenith_main_task) { xenith_raise("only the main program can wait for all tasks", "XEN300", "Task Error"); return; }
    while (xenith_main_task.after) xenith_host_task_wait(xenith_main_task.after->id);
}
void xenith_host_task_pause(void) { if (xenith_task_count) { xenith_make_ready(xenith_task); xenith_give_way(); } }
void xenith_host_task_processors(int64_t *out) { long count = sysconf(_SC_NPROCESSORS_ONLN); out[0] = count < 1 ? 1 : count; }

// --- Several processes ---

static volatile sig_atomic_t xenith_asked_to_stop;
static volatile sig_atomic_t xenith_stop_count;
static void xenith_ask_to_stop(int signal) { xenith_asked_to_stop = signal; xenith_stop_count++; }

// `wait_for_stop`. The first signal lets the program finish what it does. Another one ends it
// at once, unless it comes with the first: Ctrl-C reaches a worker directly and also through
// the process that started it.
static int xenith_stop_pipe[2] = {-1, -1};
static volatile int64_t xenith_stop_began;
static void xenith_stop_handler(int number) {
    int saved = errno; int64_t now = xenith_now();
    if (!xenith_stop_began) { xenith_stop_began = now; (void)!write(xenith_stop_pipe[1], "", 1); }
    else if (now - xenith_stop_began > 500000000) { signal(number, SIG_DFL); raise(number); }
    errno = saved;
}
void xenith_host_task_wait_for_stop(void) {
    if (xenith_stop_pipe[0] < 0) {
        int ends[2]; if (pipe(ends)) { xenith_raise("unable to wait for a signal", "XEN300", "Task Error"); return; }
        for (int i = 0; i < 2; i++) { fcntl(ends[i], F_SETFD, FD_CLOEXEC); fcntl(ends[i], F_SETFL, O_NONBLOCK); }
        xenith_stop_pipe[0] = ends[0]; xenith_stop_pipe[1] = ends[1];
        struct sigaction stop; memset(&stop, 0, sizeof(stop)); stop.sa_handler = xenith_stop_handler; stop.sa_flags = SA_RESTART; sigemptyset(&stop.sa_mask);
        const int signals[] = {SIGINT, SIGTERM, SIGHUP};
        // What the program was told to ignore, as `nohup` does, stays ignored.
        for (int i = 0; i < 3; i++) { struct sigaction before; if (!sigaction(signals[i], NULL, &before) && before.sa_handler != SIG_IGN) sigaction(signals[i], &stop, NULL); }
    }
    while (!xenith_stop_began) xenith_wait_socket(xenith_stop_pipe[0], 0, -1);
}
// In shared.c.
static int xenith_shared_before(int64_t count);
static void xenith_shared_in(int64_t number);
static void xenith_shared_ended(pid_t pid);
// Ends a worker when the process that started it is gone, however that ended.
static void *xenith_watch_parent(void *argument) { char byte; ssize_t count; do { count = read((int)(intptr_t)argument, &byte, 1); } while (count > 0 || (count < 0 && errno == EINTR)); _exit(1); return NULL; }
void xenith_host_task_workers(int64_t count, int64_t *out) {
    out[0] = 0;
    if (count < 1 || count > 1024) { xenith_raise("the number of workers must be from 1 to 1024", "XEN300", "Task Error"); return; }
    if (xenith_task_count || xenith_helpers) { xenith_raise("start the workers before any task", "XEN300", "Task Error"); return; }
    int alive[2]; pid_t *workers = calloc((size_t)count, sizeof(pid_t)); int64_t *started = calloc((size_t)count, sizeof(int64_t));
    if (!workers || !started || !xenith_shared_before(count) || pipe(alive)) { free(workers); free(started); xenith_raise("unable to start the workers", "XEN300", "Task Error"); return; }
    fcntl(alive[0], F_SETFD, FD_CLOEXEC); fcntl(alive[1], F_SETFD, FD_CLOEXEC);
    fflush(NULL);
    const int signals[] = {SIGINT, SIGTERM, SIGHUP}; struct sigaction stop, before[3]; memset(&stop, 0, sizeof(stop)); stop.sa_handler = xenith_ask_to_stop; sigemptyset(&stop.sa_mask);
    // They stay blocked except while waiting, so that none gets lost in between.
    sigset_t blocked, open; sigemptyset(&blocked); for (int i = 0; i < 3; i++) sigaddset(&blocked, signals[i]); sigaddset(&blocked, SIGCHLD);
    sigprocmask(SIG_BLOCK, &blocked, &open);
    struct sigaction child, child_before; child = stop; child.sa_handler = xenith_ignore_signal; sigaction(SIGCHLD, &child, &child_before);
    for (int i = 0; i < 3; i++) sigaction(signals[i], &stop, &before[i]);
    int64_t running = 0; int passed_on = 0;
    for (;;) {
        int64_t wait = -1, now = xenith_now();
        for (int64_t i = 0; i < count && !xenith_asked_to_stop; i++) {
            if (workers[i]) continue;
            // One that ends right after it starts is not started over and over at once.
            int64_t due = started[i] ? started[i] + 1000000000 - now : 0;
            if (due > 0) { if (wait < 0 || due < wait) wait = due; continue; }
            pid_t pid = fork();
            if (pid == 0) {
                for (int j = 0; j < 3; j++) sigaction(signals[j], &before[j], NULL);
                sigaction(SIGCHLD, &child_before, NULL); sigprocmask(SIG_SETMASK, &open, NULL);
                close(alive[1]); free(workers); free(started);
                // Each needs its own way to hear about its sockets.
                if (xenith_events >= 0) { close(xenith_events); xenith_events = -1; }
#if !defined(__linux__)
                xenith_change_count = 0;
#endif
                if (xenith_helper_done[0] >= 0) { close(xenith_helper_done[0]); close(xenith_helper_done[1]); xenith_helper_done[0] = xenith_helper_done[1] = -1; }
                pthread_t thread; if (!pthread_create(&thread, NULL, xenith_watch_parent, (void *)(intptr_t)alive[0])) pthread_detach(thread);
                xenith_shared_in(i); out[0] = i + 1; return;
            }
            started[i] = now;
            if (pid < 0) { fprintf(stderr, "Xenith: unable to start worker %lld: %s\n", (long long)i + 1, strerror(errno)); wait = 1000000000; continue; }
            workers[i] = pid; running++;
        }
        if (xenith_asked_to_stop) { int asked = xenith_stop_count; if (asked != passed_on) for (int64_t i = 0; i < count; i++) if (workers[i] > 0) kill(workers[i], SIGTERM); passed_on = asked; if (!running) break; wait = -1; }
        if (!running && wait < 0) break;
        struct timespec limit = {wait / 1000000000, wait % 1000000000};
        pselect(0, NULL, NULL, NULL, wait < 0 ? NULL : &limit, &open);
        int status; pid_t pid;
        for (int64_t i = 0; i < count; i++) {
            if (workers[i] <= 0) continue;
            do { pid = waitpid(workers[i], &status, WNOHANG); } while (pid < 0 && errno == EINTR);
            if (pid != workers[i]) continue;
            xenith_shared_ended(pid); running--; workers[i] = 0;
            // One that is done stays done. One that failed is started again.
            if (WIFEXITED(status) && WEXITSTATUS(status) == 0) workers[i] = -1;
            else if (!xenith_asked_to_stop) fprintf(stderr, "Xenith: worker %lld ended with %s %d, starting it again\n", (long long)i + 1, WIFSIGNALED(status) ? "signal" : "status", WIFSIGNALED(status) ? WTERMSIG(status) : WEXITSTATUS(status));
        }
    }
    if (xenith_asked_to_stop) { signal(xenith_asked_to_stop, SIG_DFL); sigprocmask(SIG_SETMASK, &open, NULL); raise(xenith_asked_to_stop); }
    exit(0);
}

// --- Databases ---

// What SQLite does that can take long. While it works on a database, that belongs to one
// task, which also gets to read the error message before another one goes on.
typedef struct XenithGuard { sqlite3 *database; XenithTask *waiting; struct XenithGuard *next; } XenithGuard;
static XenithGuard *xenith_guards;
static void xenith_sqlite_wait(sqlite3 *database) {
    for (XenithGuard *guard = xenith_guards; guard;) {
        if (guard->database != database) { guard = guard->next; continue; }
        xenith_wait_in(&guard->waiting);
        xenith_give_way();
        guard = xenith_guards;
    }
}
static void xenith_sqlite_run(sqlite3 *database, void (*run)(void *), void *argument) {
    if (!xenith_task_count) { run(argument); return; }
    xenith_sqlite_wait(database);
    XenithGuard guard = {database, NULL, xenith_guards}; xenith_guards = &guard;
    xenith_blocking(run, argument);
    XenithGuard **place = &xenith_guards; while (*place != &guard) place = &(*place)->next;
    *place = guard.next;
    for (XenithTask *task = guard.waiting, *next; task; task = next) { next = task->next; xenith_make_ready(task); }
}
typedef struct { sqlite3 *database; sqlite3_stmt *statement; const char *sql; char ***rows; int *row_count, *column_count; char **message; int result; int64_t took; } XenithSqlite;
#undef sqlite3_step
#undef sqlite3_exec
#undef sqlite3_get_table
#undef sqlite3_prepare_v2
#undef sqlite3_close
#undef sqlite3_finalize
#undef sqlite3_open
static void xenith_sqlite_do_step(void *raw) { XenithSqlite *work = raw; int64_t start = xenith_now(); work->result = sqlite3_step(work->statement); work->took = xenith_now() - start; }
static void xenith_sqlite_do_exec(void *raw) { XenithSqlite *work = raw; work->result = sqlite3_exec(work->database, work->sql, NULL, NULL, work->message); }
static void xenith_sqlite_do_table(void *raw) { XenithSqlite *work = raw; work->result = sqlite3_get_table(work->database, work->sql, work->rows, work->row_count, work->column_count, work->message); }
// How long SQLite waits for another process that writes, in milliseconds.
#define XENITH_SQLITE_PATIENCE 5000

// Statements that were used before, so that SQLite doesn't have to read their text again. Each
// connection has its own, the ones used last first.
#define XENITH_STATEMENTS 32
#define XENITH_STATEMENT_LENGTH 4096
typedef struct XenithStatement {
    sqlite3_stmt *statement; char *sql; int length, in_use;
    // Whether it only reads, and how long it took to its first row the last time, or -1.
    int reads; int64_t took;
    struct XenithStatement *next;
} XenithStatement;
typedef struct XenithStatements { sqlite3 *database; XenithStatement *first; int count, own_patience; struct XenithStatements *next; } XenithStatements;
static XenithStatements *xenith_statements;
static XenithStatements *xenith_statements_of(sqlite3 *database, int make) {
    XenithStatements *all = xenith_statements;
    while (all && all->database != database) all = all->next;
    if (!all && make && (all = calloc(1, sizeof(*all)))) { all->database = database; all->next = xenith_statements; xenith_statements = all; }
    return all;
}
static XenithStatement *xenith_statement_of(sqlite3_stmt *statement) {
    XenithStatements *all = statement && sqlite3_db_handle ? xenith_statements_of(sqlite3_db_handle(statement), 0) : NULL;
    XenithStatement *known = all ? all->first : NULL;
    while (known && known->statement != statement) known = known->next;
    return known;
}
static int xenith_sql_starts(const char *sql, int length, const char *word) { int size = (int)strlen(word); return length > size && !strncasecmp(sql, word, (size_t)size) && strchr(" \t\r\n", sql[size]); }
// The columns of `*` change with the table, so SQLite has to look at them each time.
static int xenith_sql_is_kept(const char *sql, int length) {
    if (length > XENITH_STATEMENT_LENGTH || !sqlite3_clear_bindings || !sqlite3_reset || !sqlite3_db_handle) return 0;
    if (!xenith_sql_starts(sql, length, "SELECT") && !xenith_sql_starts(sql, length, "INSERT") && !xenith_sql_starts(sql, length, "UPDATE") && !xenith_sql_starts(sql, length, "DELETE")) return 0;
    for (int i = 1; i < length; i++) if (sql[i] == '*' && sql[i - 1] != '(') return 0;
    return 1;
}
// Makes room for one more, by giving up the one that wasn't used for the longest time.
static int xenith_statements_room(XenithStatements *all) {
    if (all->count < XENITH_STATEMENTS) return 1;
    XenithStatement **oldest = NULL;
    for (XenithStatement **place = &all->first; *place; place = &(*place)->next) if (!(*place)->in_use) oldest = place;
    if (!oldest) return 0;
    XenithStatement *gone = *oldest; *oldest = gone->next; all->count--;
    sqlite3_finalize(gone->statement); free(gone->sql); free(gone);
    return 1;
}

// A read that was this fast the last time, in nanoseconds, runs right here. Handing it to a
// thread would take longer. One that turns out to be slow is stopped, and starts again there.
#define XENITH_QUICK 200000
#define XENITH_QUICK_OPERATIONS 500
static int64_t xenith_quick_until;
static int xenith_no_longer_quick(void *unused) { (void)unused; return xenith_now() > xenith_quick_until; }
static int xenith_sqlite_quick(sqlite3 *database, XenithStatement *known, int *result) {
    XenithStatements *all = xenith_statements_of(database, 0);
    if (!known || !all || all->own_patience || !known->reads || known->took < 0 || known->took > XENITH_QUICK || !sqlite3_progress_handler || !sqlite3_busy_timeout) return 0;
    int64_t start = xenith_now(); xenith_quick_until = start + 2 * XENITH_QUICK;
    sqlite3_progress_handler(database, XENITH_QUICK_OPERATIONS, xenith_no_longer_quick, NULL); sqlite3_busy_timeout(database, 0);
    *result = sqlite3_step(known->statement);
    sqlite3_progress_handler(database, 0, NULL, NULL); sqlite3_busy_timeout(database, XENITH_SQLITE_PATIENCE);
    known->took = xenith_now() - start;
    int code = *result & 255;
    if (code != SQLITE_INTERRUPT && code != SQLITE_BUSY && code != SQLITE_LOCKED) return 1;
    sqlite3_reset(known->statement); known->took = -1;
    return 0;
}
static int xenith_sqlite_step(sqlite3_stmt *statement) {
    // Sorting, grouping and waiting for a lock happen before the first row. The rows after
    // it come quickly, and handing over each would take longer than they do.
    if (!xenith_task_count || !sqlite3_stmt_busy || !sqlite3_db_handle) return sqlite3_step(statement);
    sqlite3 *database = sqlite3_db_handle(statement); int result;
    xenith_sqlite_wait(database);
    if (sqlite3_stmt_busy(statement)) return sqlite3_step(statement);
    XenithStatement *known = xenith_statement_of(statement);
    if (xenith_sqlite_quick(database, known, &result)) return result;
    XenithSqlite work = {.database = database, .statement = statement}; xenith_sqlite_run(database, xenith_sqlite_do_step, &work);
    if (known) known->took = work.took;
    return work.result;
}
static void xenith_sqlite_patience(sqlite3 *, const char *, int);
static int xenith_sqlite_exec(sqlite3 *database, const char *sql, void *callback, void *argument, char **message) { if (strlen(sql) < 200) xenith_sqlite_patience(database, sql, (int)strlen(sql)); XenithSqlite work = {.database = database, .sql = sql, .message = message}; xenith_sqlite_run(database, xenith_sqlite_do_exec, &work); return work.result; }
static int xenith_sqlite_table(sqlite3 *database, const char *sql, char ***rows, int *row_count, int *column_count, char **message) { XenithSqlite work = {.database = database, .sql = sql, .rows = rows, .row_count = row_count, .column_count = column_count, .message = message}; xenith_sqlite_run(database, xenith_sqlite_do_table, &work); return work.result; }
// Whoever changes how long SQLite waits for others has to keep that.
static void xenith_sqlite_patience(sqlite3 *database, const char *sql, int length) {
    for (int i = 0; i + 4 <= length; i++) if (!strncasecmp(sql + i, "busy", 4)) { XenithStatements *all = xenith_statements_of(database, 1); if (all) all->own_patience = 1; return; }
}
static int xenith_sqlite_prepare(sqlite3 *database, const char *sql, int length, sqlite3_stmt **statement, const char **rest) {
    xenith_sqlite_wait(database);
    int is_kept = xenith_sql_is_kept(sql, length);
    if (!is_kept) { if (length < 200) xenith_sqlite_patience(database, sql, length); return sqlite3_prepare_v2(database, sql, length, statement, rest); }
    XenithStatements *all = xenith_statements_of(database, 1);
    for (XenithStatement **place = all ? &all->first : NULL; place && *place; place = &(*place)->next) {
        XenithStatement *known = *place;
        if (known->in_use || known->length != length || memcmp(known->sql, sql, (size_t)length)) continue;
        *place = known->next; known->next = all->first; all->first = known;
        known->in_use = 1; *statement = known->statement;
        return SQLITE_OK;
    }
    int result = sqlite3_prepare_v2(database, sql, length, statement, rest);
    if (result != SQLITE_OK || !*statement || !all || !xenith_statements_room(all)) return result;
    XenithStatement *made = calloc(1, sizeof(*made)); char *text = malloc((size_t)length);
    if (!made || !text) { free(made); free(text); return result; }
    memcpy(text, sql, (size_t)length);
    *made = (XenithStatement){.statement = *statement, .sql = text, .length = length, .in_use = 1, .took = -1, .next = all->first};
    made->reads = sqlite3_stmt_readonly && sqlite3_stmt_readonly(*statement) && xenith_sql_starts(sql, length, "SELECT");
    all->first = made; all->count++;
    return result;
}
static int xenith_sqlite_finalize(sqlite3_stmt *statement) {
    XenithStatement *known = xenith_statement_of(statement);
    if (!known) return sqlite3_finalize(statement);
    known->in_use = 0; int result = sqlite3_reset(statement); sqlite3_clear_bindings(statement);
    return result;
}
// The helper threads use a connection that this one may look at, so it needs its own lock.
// Another process that writes is waited for, a few seconds at most.
static int xenith_sqlite_open(const char *path, sqlite3 **database) {
    int result = sqlite3_open_v2 ? sqlite3_open_v2(path, database, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX, NULL) : sqlite3_open(path, database);
    if (result == SQLITE_OK && sqlite3_busy_timeout) sqlite3_busy_timeout(*database, XENITH_SQLITE_PATIENCE);
    return result;
}
static int xenith_sqlite_close(sqlite3 *database) {
    xenith_sqlite_wait(database);
    XenithStatements **place = &xenith_statements; while (*place && (*place)->database != database) place = &(*place)->next;
    XenithStatements *all = *place;
    if (all) {
        *place = all->next;
        for (XenithStatement *known = all->first, *next; known; known = next) { next = known->next; if (!known->in_use) sqlite3_finalize(known->statement); free(known->sql); free(known); }
        free(all);
    }
    return sqlite3_close(database);
}

// --- TLS ---

// The library is loaded when a program first uses TLS, so that others don't need it. macOS
// has LibreSSL, and stops programs that load it without a version.
#define XENITH_TLS_FUNCTIONS(F) \
    F(const void *, TLS_server_method, (void)) \
    F(const void *, TLS_client_method, (void)) \
    F(void *, SSL_CTX_new, (const void *)) \
    F(void, SSL_CTX_free, (void *)) \
    F(long, SSL_CTX_ctrl, (void *, int, long, void *)) \
    F(int, SSL_CTX_use_certificate_chain_file, (void *, const char *)) \
    F(int, SSL_CTX_use_PrivateKey_file, (void *, const char *, int)) \
    F(int, SSL_CTX_check_private_key, (const void *)) \
    F(int, SSL_CTX_set_default_verify_paths, (void *)) \
    F(int, SSL_CTX_load_verify_locations, (void *, const char *, const char *)) \
    F(void, SSL_CTX_set_verify, (void *, int, void *)) \
    F(void *, SSL_new, (void *)) \
    F(void, SSL_free, (void *)) \
    F(int, SSL_set_fd, (void *, int)) \
    F(long, SSL_ctrl, (void *, int, long, void *)) \
    F(void *, SSL_get0_param, (void *)) \
    F(int, X509_VERIFY_PARAM_set1_host, (void *, const char *, size_t)) \
    F(int, X509_VERIFY_PARAM_set1_ip_asc, (void *, const char *)) \
    F(int, SSL_accept, (void *)) \
    F(int, SSL_connect, (void *)) \
    F(int, SSL_read, (void *, void *, int)) \
    F(int, SSL_write, (void *, const void *, int)) \
    F(int, SSL_shutdown, (void *)) \
    F(int, SSL_get_error, (const void *, int)) \
    F(long, SSL_get_verify_result, (const void *)) \
    F(const char *, X509_verify_cert_error_string, (long)) \
    F(unsigned long, ERR_get_error, (void)) \
    F(void, ERR_error_string_n, (unsigned long, char *, size_t)) \
    F(void, ERR_clear_error, (void))
#define XENITH_TLS_FIELD(result, name, parameters) result (*name) parameters;
static struct { XENITH_TLS_FUNCTIONS(XENITH_TLS_FIELD) } xenith_tls;
static int xenith_tls_loaded;
static int xenith_tls_load(void) {
    if (xenith_tls_loaded) return 1;
    static const char *const libraries[] = {
#if defined(__APPLE__)
        "/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib", "/usr/local/opt/openssl@3/lib/libssl.3.dylib", "/usr/lib/libssl.48.dylib", "/usr/lib/libssl.46.dylib",
#else
        "libssl.so.3", "libssl.so.1.1", "libssl.so.60", "libssl.so.59",
#endif
    };
    for (size_t i = 0; i < sizeof(libraries) / sizeof(*libraries); i++) {
        void *library = dlopen(libraries[i], RTLD_NOW | RTLD_LOCAL);
        if (!library) continue;
        int complete = 1;
#define XENITH_TLS_LOAD(result, name, parameters) if (!(*(void **)&xenith_tls.name = dlsym(library, #name))) complete = 0;
        XENITH_TLS_FUNCTIONS(XENITH_TLS_LOAD)
        if (!complete) { dlclose(library); continue; }
        // The library writes to sockets that the other side may have closed. Other programs
        // that this one starts don't inherit a handler, as they would SIG_IGN.
        struct sigaction before; if (!sigaction(SIGPIPE, NULL, &before) && before.sa_handler == SIG_DFL) signal(SIGPIPE, xenith_ignore_signal);
        return xenith_tls_loaded = 1;
    }
    return 0;
}

// The TLS of each connection that has it, by its number.
static void **xenith_secure;
static int64_t xenith_secure_room;
static void *xenith_secure_of(int64_t connection) { return connection >= 0 && connection < xenith_secure_room ? xenith_secure[connection] : NULL; }

// What is known of each socket, by its number, so that the system isn't asked each time.
typedef struct {
    // How long it may take to read or write, as `timeout` set it: in milliseconds, -1 for as
    // long as it takes, or 0 if that isn't known yet.
    int64_t limits[2];
    // Whether the last read took all that was there, and whether something was sent since. The
    // other side has to answer first then, so there is nothing to read yet.
    unsigned char is_empty, is_asked;
} XenithSocket;
static XenithSocket *xenith_known_sockets;
static int xenith_known_room;
static XenithSocket *xenith_socket_known(int fd) {
    static XenithSocket nothing;
    if (fd >= xenith_known_room) {
        int room = xenith_known_room ? xenith_known_room : 64; while (room <= fd) room *= 2;
        XenithSocket *grown = fd < 0 ? NULL : realloc(xenith_known_sockets, (size_t)room * sizeof(*grown));
        if (!grown) { memset(&nothing, 0, sizeof(nothing)); return &nothing; }
        memset(grown + xenith_known_room, 0, (size_t)(room - xenith_known_room) * sizeof(*grown));
        xenith_known_sockets = grown; xenith_known_room = room;
    }
    return fd < 0 ? &nothing : &xenith_known_sockets[fd];
}
static void xenith_socket_forget(int fd) { if (fd >= 0 && fd < xenith_known_room) memset(&xenith_known_sockets[fd], 0, sizeof(XenithSocket)); }
static int64_t xenith_socket_limit(int fd, int writes) {
    XenithSocket *known = xenith_socket_known(fd);
    if (!known->limits[writes]) {
        struct timeval limit = {0, 0}; socklen_t size = sizeof(limit);
        int is_set = !getsockopt(fd, SOL_SOCKET, writes ? SO_SNDTIMEO : SO_RCVTIMEO, &limit, &size) && (limit.tv_sec || limit.tv_usec);
        known->limits[writes] = is_set ? (int64_t)limit.tv_sec * 1000 + (limit.tv_usec + 999) / 1000 : -1;
    }
    return known->limits[writes];
}

static const char xenith_timed_out[] = "the TCP connection took too long", xenith_closed_here[] = "the TCP connection was closed by another task";
// After a call to the library that gave `result`: waits for what it needs to go on, and
// gives NULL, or says what is wrong. An end of the connection is an empty text.
static const char *xenith_tls_wait(void *secure, int fd, int result) {
    static char message[256];
    int system = errno, reason = xenith_tls.SSL_get_error(secure, result);
    if (reason == 2 || reason == 3) {
        int writes = reason == 3, waited = xenith_wait_socket(fd, writes, xenith_socket_limit(fd, writes));
        return waited > 0 ? NULL : waited ? xenith_closed_here : xenith_timed_out;
    }
    if (reason == 6) return "";
    long trust = xenith_tls.SSL_get_verify_result(secure);
    unsigned long code = xenith_tls.ERR_get_error();
    if (trust) snprintf(message, sizeof(message), "the certificate is not trusted: %s", xenith_tls.X509_verify_cert_error_string(trust));
    else if (code) { char detail[200]; xenith_tls.ERR_error_string_n(code, detail, sizeof(detail)); const char *last = strrchr(detail, ':'); snprintf(message, sizeof(message), "TLS failed: %s", last && last[1] ? last + 1 : detail); }
    else snprintf(message, sizeof(message), "TLS failed: %s", result < 0 && system ? strerror(system) : "the other side ended the connection");
    return message;
}
static const char *xenith_tls_start(void *context, int fd, const char *host) {
    if (fd >= xenith_secure_room) {
        int64_t room = xenith_secure_room ? xenith_secure_room : 64; while (room <= fd) room *= 2;
        void **grown = realloc(xenith_secure, (size_t)room * sizeof(*grown)); if (!grown) return "no memory left for a TLS connection";
        memset(grown + xenith_secure_room, 0, (size_t)(room - xenith_secure_room) * sizeof(*grown)); xenith_secure = grown; xenith_secure_room = room;
    }
    if (xenith_secure[fd]) return "the connection has TLS already";
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    void *secure = xenith_tls.SSL_new(context);
    if (!secure || !xenith_tls.SSL_set_fd(secure, fd)) { if (secure) xenith_tls.SSL_free(secure); return "unable to prepare the TLS connection"; }
    if (host) {
        void *rules = xenith_tls.SSL_get0_param(secure);
        // A name is sent along, so that a server with several certificates knows which one to use.
        if (!xenith_tls.X509_VERIFY_PARAM_set1_ip_asc(rules, host) && (!xenith_tls.X509_VERIFY_PARAM_set1_host(rules, host, strlen(host)) || !xenith_tls.SSL_ctrl(secure, 55, 0, (void *)host))) { xenith_tls.SSL_free(secure); return "the host name is invalid"; }
    }
    const char *problem = NULL;
    for (;;) {
        xenith_tls.ERR_clear_error(); errno = 0;
        int result = host ? xenith_tls.SSL_connect(secure) : xenith_tls.SSL_accept(secure);
        if (result == 1) break;
        if ((problem = xenith_tls_wait(secure, fd, result))) { xenith_tls.SSL_free(secure); return *problem ? problem : "the other side ended the connection"; }
    }
    xenith_secure[fd] = secure;
    return NULL;
}
static char *xenith_path_of(const unsigned char *text, int64_t length) { char *path = malloc((size_t)length + 1); if (!path) { xenith_allocation_failure(); return NULL; } memcpy(path, text, (size_t)length); path[length] = 0; return path; }
static void *xenith_tls_context(int server) {
    void *context = xenith_tls.SSL_CTX_new(server ? xenith_tls.TLS_server_method() : xenith_tls.TLS_client_method());
    // TLS 1.2 is the oldest that is still safe. The others allow a write to be done in parts,
    // and free the buffers of connections that wait.
    if (context) { xenith_tls.SSL_CTX_ctrl(context, 123, 0x0303, NULL); xenith_tls.SSL_CTX_ctrl(context, 33, 1 | 2 | 16, NULL); }
    return context;
}
static const char xenith_no_tls[] = "no TLS library was found: install OpenSSL 3";
void xenith_host_tls_server(const unsigned char *certificate, int64_t certificate_length, const unsigned char *key, int64_t key_length, int64_t *out) {
    out[0] = 0; xenith_host_text(out + 1, NULL, 0);
    if (!xenith_tls_load()) { xenith_host_text(out + 1, xenith_no_tls, sizeof(xenith_no_tls) - 1); return; }
    char *certificate_path = xenith_path_of(certificate, certificate_length), *key_path = xenith_path_of(key, key_length);
    const char *problem = NULL; void *context = certificate_path && key_path ? xenith_tls_context(1) : NULL;
    if (!context) problem = "unable to prepare TLS";
    else if (xenith_tls.SSL_CTX_use_certificate_chain_file(context, certificate_path) != 1) problem = "unable to read the certificate file";
    else if (xenith_tls.SSL_CTX_use_PrivateKey_file(context, key_path, 1) != 1) problem = "unable to use the key file: it is missing, not a key, or for another certificate";
    else if (xenith_tls.SSL_CTX_check_private_key(context) != 1) problem = "the key is not the one for the certificate";
    free(certificate_path); free(key_path); xenith_tls.ERR_clear_error();
    if (problem) { if (context) xenith_tls.SSL_CTX_free(context); xenith_host_text(out + 1, problem, (int64_t)strlen(problem)); return; }
    out[0] = (int64_t)(intptr_t)context;
}
void xenith_host_tls_secure(int64_t server, int64_t connection, int64_t *out) {
    xenith_host_text(out, NULL, 0);
    const char *problem = !server || connection < 0 ? "the TLS server or the connection is invalid" : xenith_tls_start((void *)(intptr_t)server, (int)connection, NULL);
    if (problem) xenith_host_text(out, problem, (int64_t)strlen(problem));
}

// --- TCP ---

typedef struct { const char *host, *service; struct addrinfo hints, *result; int status; } XenithLookup;
static void xenith_lookup(void *raw) { XenithLookup *lookup = raw; lookup->status = getaddrinfo(lookup->host, lookup->service, &lookup->hints, &lookup->result); }
static int xenith_tcp_parse_endpoint(const unsigned char *address, int64_t length, struct sockaddr_storage *out, socklen_t *out_len) {
    if (length <= 0 || length >= 256) return 0;
    char buffer[256]; memcpy(buffer, address, (size_t)length); buffer[length] = 0;
    char *host = buffer, *service = NULL;
    if (buffer[0] == '[') { char *closing = strchr(buffer, ']'); if (!closing || closing[1] != ':') return 0; *closing = 0; host = buffer + 1; service = closing + 2; }
    else { service = strrchr(buffer, ':'); if (!service || service == buffer || !service[1]) return 0; *service++ = 0; }
    char *end = NULL; long port = strtol(service, &end, 10); if (!end || *end || port < 0 || port > 65535) return 0;
    XenithLookup lookup; memset(&lookup, 0, sizeof(lookup));
    lookup.host = host; lookup.service = service; lookup.hints.ai_family = strchr(host, ':') ? AF_UNSPEC : AF_INET; lookup.hints.ai_socktype = SOCK_STREAM;
    // Only a name has to be looked up, which can take a while.
    lookup.hints.ai_flags = AI_NUMERICHOST; xenith_lookup(&lookup);
    if (lookup.status) { lookup.hints.ai_flags = 0; lookup.result = NULL; xenith_blocking(xenith_lookup, &lookup); }
    if (lookup.status || !lookup.result) return 0;
    int fits = lookup.result->ai_addrlen <= sizeof(*out);
    if (fits) { memcpy(out, lookup.result->ai_addr, lookup.result->ai_addrlen); *out_len = lookup.result->ai_addrlen; }
    freeaddrinfo(lookup.result); return fits;
}
// Sockets never block: whoever needs one waits with `xenith_wait_socket`. Programs that
// this one starts don't get them, which would keep connections open.
static void xenith_socket_prepare(int fd) {
    xenith_socket_forget(fd);
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK); fcntl(fd, F_SETFD, FD_CLOEXEC);
#if defined(SO_NOSIGPIPE)
    int on = 1; setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof(on));
#endif
}
#if defined(MSG_NOSIGNAL)
#define XENITH_SEND_FLAGS MSG_NOSIGNAL
#else
#define XENITH_SEND_FLAGS 0
#endif
// Sends each write at once, not after waiting for more.
static void xenith_socket_hurry(int fd) { int on = 1; setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &on, sizeof(on)); }
int64_t xenith_tcp_bind(const unsigned char *address, int64_t length, int64_t backlog) {
    struct sockaddr_storage endpoint; socklen_t endpoint_len = 0;
    if (backlog <= 0 || backlog > 4096 || !xenith_tcp_parse_endpoint(address, length, &endpoint, &endpoint_len)) { xenith_raise("TCP address or backlog is invalid", "XEN300", "TCP Error"); return -1; }
    int fd = socket(endpoint.ss_family, SOCK_STREAM, 0);
    if (fd < 0) { xenith_raise("unable to create TCP listener", "XEN300", "TCP Error"); return -1; }
    int reuse = 1; setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse)); xenith_socket_prepare(fd);
    if (bind(fd, (struct sockaddr *)&endpoint, endpoint_len) < 0 || listen(fd, (int)backlog) < 0) { close(fd); xenith_raise("unable to bind TCP listener", "XEN300", "TCP Error"); return -1; }
    return (int64_t)fd;
}
int64_t xenith_tcp_accept(int64_t listener) {
    const char *problem = "unable to accept TCP connection";
    for (;;) {
        int fd = accept((int)listener, NULL, NULL);
        if (fd >= 0) { xenith_socket_prepare(fd); xenith_socket_hurry(fd); xenith_breathe(); return (int64_t)fd; }
        if (errno == EINTR || errno == ECONNABORTED) continue;
        if (errno != EAGAIN && errno != EWOULDBLOCK) break;
        int waited = xenith_wait_socket((int)listener, 0, xenith_socket_limit((int)listener, 0));
        if (waited <= 0) { problem = waited ? "the TCP listener was closed by another task" : "no TCP connection came in time"; break; }
    }
    xenith_raise(problem, "XEN300", "TCP Error"); return -1;
}
void xenith_tcp_read(int64_t connection, int64_t maximum, void **out, unsigned char **error, int64_t *error_len) {
    *out = NULL; *error = xenith_empty_text; *error_len = 0;
    if (maximum <= 0 || maximum > 67108864) { xenith_fs_error("TCP read size must be between 1 and 67108864", error, error_len); return; }
    unsigned char small[16384], *buffer = maximum <= (int64_t)sizeof(small) ? small : malloc((size_t)maximum);
    if (!buffer) { xenith_allocation_failure(); return; }
    int fd = (int)connection; int64_t received = 0; const char *problem = NULL;
    XenithSocket *known = xenith_socket_known(fd); int waits = xenith_task_count && known->is_empty && known->is_asked && !xenith_secure_of(connection);
    for (;;) {
        if (waits) {
            waits = 0; int waited = xenith_wait_socket(fd, 0, xenith_socket_limit(fd, 0));
            if (waited <= 0) { problem = waited ? xenith_closed_here : xenith_timed_out; break; }
        }
        // Another task may have closed the connection while this one waited.
        void *secure = xenith_secure_of(connection);
        if (secure) {
            xenith_tls.ERR_clear_error(); errno = 0;
            int count = xenith_tls.SSL_read(secure, buffer, (int)maximum);
            if (count > 0) { received = count; break; }
            problem = xenith_tls_wait(secure, fd, count);
            if (problem) { if (!*problem) problem = NULL; break; }
            continue;
        }
        received = recv(fd, buffer, (size_t)maximum, 0);
        if (received >= 0) { known = xenith_socket_known(fd); known->is_empty = received < maximum; known->is_asked = 0; break; }
        if (errno == EINTR) continue;
        if (errno != EAGAIN && errno != EWOULDBLOCK) { problem = "unable to read TCP connection"; break; }
        int waited = xenith_wait_socket(fd, 0, xenith_socket_limit(fd, 0));
        if (waited <= 0) { problem = waited ? xenith_closed_here : xenith_timed_out; break; }
    }
    if (problem) xenith_fs_error(problem, error, error_len); else *out = xenith_bytes_new(buffer, received);
    if (buffer != small) free(buffer);
    if (!problem) xenith_breathe();
}
void xenith_tcp_write(int64_t connection, void *raw, unsigned char **error, int64_t *error_len) {
    *error = xenith_empty_text; *error_len = 0;
    XenithList *bytes = raw;
    if (connection < 0 || !bytes || bytes->length < 0) { xenith_fs_error("invalid TCP payload", error, error_len); return; }
    int fd = (int)connection; int64_t sent = 0; const char *problem = NULL;
    while (sent < bytes->length) {
        int64_t left = bytes->length - sent; void *secure = xenith_secure_of(connection);
        if (secure) {
            xenith_tls.ERR_clear_error(); errno = 0;
            int count = xenith_tls.SSL_write(secure, bytes->data + sent, left > 1 << 30 ? 1 << 30 : (int)left);
            if (count > 0) { sent += count; continue; }
            problem = xenith_tls_wait(secure, fd, count);
            if (problem) { if (!*problem) problem = "the other side ended the connection"; break; }
            continue;
        }
        ssize_t count = send(fd, bytes->data + sent, (size_t)left, XENITH_SEND_FLAGS);
        if (count >= 0) { sent += count; xenith_socket_known(fd)->is_asked = 1; continue; }
        if (errno == EINTR) continue;
        if (errno != EAGAIN && errno != EWOULDBLOCK) { problem = "unable to write TCP connection"; break; }
        int waited = xenith_wait_socket(fd, 1, xenith_socket_limit(fd, 1));
        if (waited <= 0) { problem = waited ? xenith_closed_here : xenith_timed_out; break; }
    }
    if (problem) xenith_fs_error(problem, error, error_len); else xenith_breathe();
}
void xenith_tcp_close(int64_t connection) {
    if (connection < 0) return;
    xenith_wake_socket((int)connection, 1, 1, -1);
    void *secure = xenith_secure_of(connection);
    // Says that this was all, without waiting for an answer.
    if (secure) { xenith_secure[connection] = NULL; xenith_tls.ERR_clear_error(); xenith_tls.SSL_shutdown(secure); xenith_tls.SSL_free(secure); xenith_tls.ERR_clear_error(); }
    xenith_socket_forget((int)connection);
    close((int)connection);
}
int64_t xenith_tcp_connect(const unsigned char *address, int64_t length) {
    struct sockaddr_storage endpoint; socklen_t endpoint_len = 0;
    if (!xenith_tcp_parse_endpoint(address, length, &endpoint, &endpoint_len)) { xenith_raise("TCP address must be a host and port", "XEN300", "TCP Error"); return -1; }
    int fd = socket(endpoint.ss_family, SOCK_STREAM, 0);
    if (fd < 0) { xenith_raise("unable to create TCP socket", "XEN300", "TCP Error"); return -1; }
    xenith_socket_prepare(fd);
    int failed = connect(fd, (struct sockaddr *)&endpoint, endpoint_len) < 0 ? errno : 0;
    if (failed == EINPROGRESS || failed == EINTR) { socklen_t size = sizeof(failed); if (xenith_wait_socket(fd, 1, -1) <= 0 || getsockopt(fd, SOL_SOCKET, SO_ERROR, &failed, &size)) failed = EIO; }
    if (failed) { close(fd); xenith_raise("unable to connect TCP socket", "XEN300", "TCP Error"); return -1; }
    xenith_socket_hurry(fd);
    return (int64_t)fd;
}
// What a client trusts: the system, or the certificates in a file, or everyone. The caller
// frees it unless `keep` says that it stays for others.
static void *xenith_tls_client(const char *path, int checks, int *keep, const char **problem) {
    static void *system, *anyone;
    void **kept = !checks ? &anyone : !*path ? &system : NULL;
    *keep = kept != NULL;
    if (kept && *kept) return *kept;
    void *context = xenith_tls_context(0);
    if (!context) { *problem = "unable to prepare TLS"; return NULL; }
    xenith_tls.SSL_CTX_set_verify(context, checks ? 1 : 0, NULL);
    if (kept) { if (checks) xenith_tls.SSL_CTX_set_default_verify_paths(context); *kept = context; }
    else if (xenith_tls.SSL_CTX_load_verify_locations(context, path, NULL) != 1) *problem = "unable to read the file of trusted certificates";
    return context;
}
void xenith_host_tls_connect(const unsigned char *address, int64_t address_length, const unsigned char *host, int64_t host_length, const unsigned char *trusted, int64_t trusted_length, int64_t *out) {
    out[0] = -1; xenith_host_text(out + 1, NULL, 0);
    if (!xenith_tls_load()) { xenith_host_text(out + 1, xenith_no_tls, sizeof(xenith_no_tls) - 1); return; }
    char *name = xenith_path_of(host, host_length), *path = xenith_path_of(trusted, trusted_length); const char *problem = NULL; int keep;
    if (!name || !path) { free(name); free(path); return; }
    void *context = xenith_tls_client(path, 1, &keep, &problem);
    int64_t fd = problem ? -1 : xenith_tcp_connect(address, address_length);
    if (fd >= 0 && (problem = xenith_tls_start(context, (int)fd, name))) { xenith_tcp_close(fd); fd = -1; }
    // The connections that use it keep it for as long as they need it.
    if (context && !keep) xenith_tls.SSL_CTX_free(context);
    xenith_tls.ERR_clear_error(); free(name); free(path);
    if (problem) xenith_host_text(out + 1, problem, (int64_t)strlen(problem));
    out[0] = fd;
}
// Makes a connection secure that is open already, for protocols that begin without TLS.
void xenith_host_tls_upgrade(int64_t connection, const unsigned char *host, int64_t host_length, const unsigned char *trusted, int64_t trusted_length, int64_t checks, int64_t *out) {
    xenith_host_text(out, NULL, 0);
    if (!xenith_tls_load()) { xenith_host_text(out, xenith_no_tls, sizeof(xenith_no_tls) - 1); return; }
    char *name = xenith_path_of(host, host_length), *path = xenith_path_of(trusted, trusted_length); const char *problem = NULL; int keep;
    if (!name || !path) { free(name); free(path); return; }
    void *context = xenith_tls_client(path, (int)checks, &keep, &problem);
    if (!problem) problem = connection < 0 ? "the connection is invalid" : xenith_tls_start(context, (int)connection, name);
    if (context && !keep) xenith_tls.SSL_CTX_free(context);
    xenith_tls.ERR_clear_error(); free(name); free(path);
    if (problem) xenith_host_text(out, problem, (int64_t)strlen(problem));
}
