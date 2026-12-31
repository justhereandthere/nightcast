/* The probe: runs inside a copy of a machine and says how the copy is.
 *
 * Once a minute of the copy's own time, and whenever it is asked, it sends one
 * datagram: the copy's clocks, its memory, its fullest disk, and the process
 * closest to its limit of open files. What the kernel warns of it passes on
 * as it is written, so the last words of a dying machine are heard.
 *
 * No library: it has to start in any image, an empty one too, and must weigh
 * nothing, since the memory it takes is memory the copy's programs would have
 * had. It is locked in memory, spared by the kernel when memory runs out, and
 * goes before everything else, so that it still answers while the rest of the
 * machine is choking.
 *
 * What it sends is written down in `said`, which engine/src/probe.rs reads. A
 * `said` that counts no processes was sent without a look at them.
 */

typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long u64;
typedef long i64;

#define PORT 40404
#define TO_ADDRESS 0x010012c6u /* 198.18.0.1, as the network has it */

enum { SAMPLE = 1, KERNEL = 2 };
enum { STARTS = 0, MINUTE = 1, ASKED = 2 };

struct said {
    char magic[4];
    u8 kind, why;
    u16 length;      /* of the text after it */
    u64 tsc;
    i64 hour, lived; /* CLOCK_REALTIME and CLOCK_BOOTTIME, nanoseconds */
    u64 memory, memory_free, memory_available, swap, swap_free; /* KiB */
    u64 disk, disk_free, inodes, inodes_free;                   /* KiB; the fullest one */
    u64 busy, counted; /* hundredths of a second of its processors */
    u64 largest_memory; /* KiB */
    u32 processes, files, files_most; /* of the process nearest its limit */
    u32 largest, fullest; /* process ids */
    char largest_name[16], fullest_name[16];
    char disk_at[32];
};

/* --- the kernel, called by hand ------------------------------------------ */

static i64 call(i64 n, i64 a, i64 b, i64 c, i64 d, i64 e, i64 f) {
    i64 r;
    register i64 r10 __asm__("r10") = d;
    register i64 r8 __asm__("r8") = e;
    register i64 r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return r;
}
#define CALL(n, a, b, c, d, e, f) call(n, (i64)(a), (i64)(b), (i64)(c), (i64)(d), (i64)(e), (i64)(f))

static i64 opened(const char *path, int flags) { return CALL(2, path, flags | 02000000, 0, 0, 0, 0); }
static void closed(i64 fd) { CALL(3, fd, 0, 0, 0, 0, 0); }

static u64 tsc(void) {
    u32 a, d;
    __asm__ volatile("lfence; rdtsc" : "=a"(a), "=d"(d));
    return (u64)d << 32 | a;
}

void *memset(void *to, int byte, u64 n) {
    u8 *p = to;
    while (n--) *p++ = (u8)byte;
    return to;
}
void *memcpy(void *to, const void *from, u64 n) {
    u8 *p = to;
    const u8 *q = from;
    while (n--) *p++ = *q++;
    return to;
}

/* --- small text ---------------------------------------------------------- */

static int begins(const char *s, const char *with) {
    while (*with)
        if (*s++ != *with++) return 0;
    return 1;
}
static u64 number(const char *s) {
    u64 n = 0;
    while (*s == ' ' || *s == '\t') s++;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}
static const char *after(const char *s, char c) {
    while (*s && *s != c) s++;
    return *s ? s + 1 : s;
}
static u64 read_all(const char *path, char *into, u64 room) {
    i64 fd = opened(path, 0);
    u64 had = 0;
    if (fd < 0) return *into = 0;
    while (had + 1 < room) {
        i64 n = CALL(0, fd, into + had, room - 1 - had, 0, 0, 0);
        if (n <= 0) break;
        had += (u64)n;
    }
    closed(fd);
    into[had] = 0;
    return had;
}
static void name_of(char *path, u32 pid, const char *what) {
    char digits[12];
    int n = 0;
    char *p = path;
    for (const char *s = "/proc/"; *s; s++) *p++ = *s;
    do digits[n++] = (char)('0' + pid % 10);
    while (pid /= 10);
    while (n) *p++ = digits[--n];
    while ((*p++ = *what++)) {}
}

/* --- what it looks at ---------------------------------------------------- */

static char text[16384];

static void look_at_memory(struct said *s) {
    read_all("/proc/meminfo", text, sizeof text);
    for (const char *l = text; *l; l = after(l, '\n')) {
        u64 n = number(after(l, ':'));
        if (begins(l, "MemTotal:")) s->memory = n;
        else if (begins(l, "MemFree:")) s->memory_free = n;
        else if (begins(l, "MemAvailable:")) s->memory_available = n;
        else if (begins(l, "SwapTotal:")) s->swap = n;
        else if (begins(l, "SwapFree:")) s->swap_free = n;
    }
}

static void look_at_processors(struct said *s) {
    read_all("/proc/stat", text, sizeof text);
    const char *p = after(text, ' ');
    for (int i = 0; i < 8; i++) {
        while (*p == ' ') p++;
        u64 n = number(p);
        s->counted += n;
        if (i != 3 && i != 4) s->busy += n;
        p = after(p, ' ');
    }
}

struct statfs {
    i64 type, block;
    u64 blocks, free, available, files, files_free;
    int id[2];
    i64 name, fragment, flags, spare[4];
};

/* The fullest of the file systems that programs write to. */
static void look_at_disks(struct said *s) {
    static const char *const kinds[] = {"ext4 ", "ext3 ", "ext2 ", "xfs ", "btrfs ", "overlay ", "zfs ", "f2fs "};
    u64 least = ~0ul;
    read_all("/proc/mounts", text, sizeof text);
    for (char *l = text; *l;) {
        char *at = (char *)after(l, ' ');
        char *kind = (char *)after(at, ' ');
        const char *how = after(kind, ' ');
        char *next = (char *)after(how, '\n');
        int counts = 0;
        for (u64 i = 0; i < sizeof kinds / sizeof *kinds; i++) counts |= begins(kind, kinds[i]);
        if (counts && begins(how, "rw") && kind > at) {
            struct statfs f;
            kind[-1] = 0;
            if (CALL(137, at, &f, 0, 0, 0, 0) == 0 && f.blocks) {
                u64 bytes = f.available * 1000 / f.blocks;
                u64 inodes = f.files ? f.files_free * 1000 / f.files : 1000;
                u64 left = bytes < inodes ? bytes : inodes;
                if (left < least) {
                    least = left;
                    s->disk = f.blocks * ((u64)f.block / 512) / 2;
                    s->disk_free = f.available * ((u64)f.block / 512) / 2;
                    s->inodes = f.files;
                    s->inodes_free = f.files_free;
                    memset(s->disk_at, 0, sizeof s->disk_at);
                    for (u64 i = 0; at[i] && i < sizeof s->disk_at - 1; i++) s->disk_at[i] = at[i];
                }
            }
        }
        l = next;
    }
}

struct entry {
    u64 inode;
    i64 offset;
    u16 length;
    u8 kind;
    char name[];
};

static u32 entries(const char *path) {
    static char some[4096];
    i64 fd = opened(path, 0200000);
    u32 count = 0;
    if (fd < 0) return 0;
    for (i64 n; (n = CALL(217, fd, some, sizeof some, 0, 0, 0)) > 0;)
        for (i64 at = 0; at < n; at += ((struct entry *)(some + at))->length) count++;
    closed(fd);
    return count > 2 ? count - 2 : 0;
}

struct name {
    u32 pid;
    char is[16];
};

/* What a program was started as: its first thread may call itself anything.
 * Asked once for each: a process that is looking for memory may keep whoever
 * asks waiting for as long as it does. */
static void named(char to_name[16], struct name *known, u32 pid) {
    if (known->pid != pid) {
        char path[48], said[256];
        const char *from = said;
        int n = 0;
        known->pid = pid;
        memset(known->is, 0, sizeof known->is);
        name_of(path, pid, "/cmdline");
        read_all(path, said, sizeof said);
        for (const char *p = said; *p && *p != ' ' && *p != ':'; p++)
            if (*p == '/') from = p + 1;
        if (*from == '-') from++;
        for (; n < 15 && from[n] && from[n] != ' ' && from[n] != ':'; n++) known->is[n] = from[n];
        if (!n) {
            name_of(path, pid, "/comm");
            read_all(path, said, sizeof said);
            for (; n < 15 && said[n] && said[n] != '\n'; n++) known->is[n] = said[n];
        }
    }
    memcpy(to_name, known->is, sizeof known->is);
}

static void look_at_processes(struct said *s, u32 self) {
    static struct name largest, fullest;
    static char some[8192];
    char path[48], line[128];
    u64 nearest = 0;
    i64 proc = opened("/proc", 0200000);
    if (proc < 0) return;
    for (i64 n; (n = CALL(217, proc, some, sizeof some, 0, 0, 0)) > 0;)
        for (i64 at = 0; at < n;) {
            struct entry *e = (struct entry *)(some + at);
            at += e->length;
            if (e->name[0] < '1' || e->name[0] > '9') continue;
            u32 pid = (u32)number(e->name);
            if (pid == self) continue;
            name_of(path, pid, "/statm");
            if (!read_all(path, line, sizeof line)) continue;
            u64 resident = number(after(line, ' ')) * 4;
            if (!resident) continue; /* a thread of the kernel's */
            s->processes++;
            if (resident > s->largest_memory) s->largest_memory = resident, s->largest = pid;
            name_of(path, pid, "/fd");
            u32 open = entries(path);
            u64 limit[2] = {0, 0};
            CALL(302, pid, 7, 0, limit, 0, 0);
            if (!open || !limit[0]) continue;
            u64 near = (u64)open * 1000000 / limit[0];
            if (near >= nearest) {
                nearest = near;
                s->fullest = pid;
                s->files = open;
                s->files_most = limit[0] > 0xffffffffu ? 0xffffffffu : (u32)limit[0];
            }
        }
    closed(proc);
    if (s->largest) named(s->largest_name, &largest, s->largest);
    if (s->fullest) named(s->fullest_name, &fullest, s->fullest);
}

/* --- what it says -------------------------------------------------------- */

static struct { u16 family, port; u32 address; u8 zero[8]; } to = {2, (PORT >> 8 | PORT << 8) & 0xffff, TO_ADDRESS, {0}};
static struct { struct said s; char words[1024]; } out;

static void begin(u8 kind, u8 why) {
    i64 t[2];
    memset(&out.s, 0, sizeof out.s);
    memcpy(out.s.magic, "ncst", 4);
    out.s.kind = kind;
    out.s.why = why;
    CALL(228, 0, t, 0, 0, 0, 0);
    out.s.tsc = tsc();
    out.s.hour = t[0] * 1000000000 + t[1];
    CALL(228, 7, t, 0, 0, 0, 0);
    out.s.lived = t[0] * 1000000000 + t[1];
}
static void send(i64 fd) { CALL(44, fd, &out, sizeof out.s + out.s.length, 0x4000, &to, sizeof to); }

static void sample(i64 fd, u8 why, u32 self) {
    static i64 looked;
    begin(SAMPLE, why);
    look_at_memory(&out.s);
    look_at_disks(&out.s);
    /* Asked five times a second, it looks at every process in one of them. */
    if (why != ASKED || out.s.lived - looked >= 950000000) {
        looked = out.s.lived;
        look_at_processors(&out.s);
        look_at_processes(&out.s, self);
    }
    send(fd);
}

/* Passes on what the kernel warns of: "<priority>,<number>,<when>,<flags>;<text>". */
static void pass_on(i64 kernel, i64 fd) {
    static char line[2048];
    for (;;) {
        i64 n = CALL(0, kernel, line, sizeof line - 1, 0, 0, 0);
        if (n == -32) continue; /* it wrote faster than was read: the next one there is */
        if (n <= 0) return;
        line[n] = 0;
        if ((number(line) & 7) > 4) continue;
        const char *words = after(line, ';');
        begin(KERNEL, 0);
        u16 length = 0;
        while (words[length] && words[length] != '\n' && length < sizeof out.words)
            out.words[length] = words[length], length++;
        out.s.length = length;
        send(fd);
    }
}

static void words(const char *s) {
    u64 n = 0;
    while (s[n]) n++;
    CALL(1, 1, s, n, 0, 0, 0);
}

__attribute__((used)) static void run(i64 *stack) {
    i64 count = stack[0];
    char **given = (char **)(stack + 1);
    struct { int fd; short want, got; } look[2];
    struct { u16 family, port; u32 address; u8 zero[8]; } here = {2, to.port, 0, {0}};
    static char asked[64];
    u32 self = (u32)CALL(39, 0, 0, 0, 0, 0, 0);

    /* "--hour NANOSECONDS": sets the copy's clock first, for one that has to begin at the hour of another. */
    if (count > 2 && begins(given[1], "--hour")) {
        u64 hour = number(given[2]);
        i64 t[2] = {(i64)(hour / 1000000000), (i64)(hour % 1000000000)};
        if (CALL(227, 0, t, 0, 0, 0, 0) != 0) words("the hour cannot be set\n"), CALL(231, 1, 0, 0, 0, 0, 0);
    }

    i64 spared = opened("/proc/self/oom_score_adj", 1);
    if (spared >= 0) CALL(1, spared, "-1000", 5, 0, 0, 0), closed(spared);
    int priority = 1;
    CALL(144, 0, 1, &priority, 0, 0, 0); /* first in, first out: before every ordinary program */
    CALL(151, 3, 0, 0, 0, 0, 0);         /* all of it stays in memory */

    i64 fd = CALL(41, 2, 2 | 02000000, 0, 0, 0, 0);
    if (fd < 0 || CALL(49, fd, &here, sizeof here, 0, 0, 0) != 0)
        words("no socket to speak on\n"), CALL(231, 1, 0, 0, 0, 0, 0);
    i64 kernel = opened("/dev/kmsg", 04000);
    if (kernel >= 0) CALL(8, kernel, 0, 2, 0, 0, 0);

    sample(fd, STARTS, self);
    words("ready\n");
    for (;;) {
        i64 t[2];
        CALL(228, 0, t, 0, 0, 0, 0);
        i64 left = 60000 - (t[0] % 60 * 1000 + t[1] / 1000000);
        look[0].fd = (int)fd, look[0].want = 1, look[0].got = 0;
        look[1].fd = (int)kernel, look[1].want = 1, look[1].got = 0;
        i64 n = CALL(7, look, kernel >= 0 ? 2 : 1, left, 0, 0, 0);
        if (n == 0) sample(fd, MINUTE, self);
        if (n > 0 && look[1].got) pass_on(kernel, fd);
        if (n > 0 && look[0].got) {
            while (CALL(45, fd, asked, sizeof asked, 0x40, 0, 0) > 0) {}
            sample(fd, ASKED, self);
        }
    }
}

__asm__(".globl _start\n_start:\n  xor %ebp, %ebp\n  mov %rsp, %rdi\n  and $-16, %rsp\n  call run\n");
