#define _GNU_SOURCE
#include <errno.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

struct stream {
    _Atomic uint64_t sample[2];
    _Atomic uint64_t switched;
    _Atomic uint64_t acknowledged;
};

static void check_lock(const char *label, void *mapping, size_t bytes) {
    if (mapping == MAP_FAILED) {
        printf("%s mmap failed: %s\n", label, strerror(errno));
        exit(2);
    }
    int result = mlock(mapping, bytes);
    printf("%s bytes=%zu mlock=%s\n", label, bytes, result ? strerror(errno) : "ok");
}

int main(void) {
    const size_t stream_bytes = 49152000;
    const size_t clip_bytes = 512UL << 20;
    const uint64_t iterations = 100000;
    struct rlimit memlock;
    if (getrlimit(RLIMIT_MEMLOCK, &memlock)) return 2;
    printf("uid=%lu memlock_limit=%llu\n", (unsigned long)getuid(),
           (unsigned long long)memlock.rlim_cur);
    struct stream *shared = mmap(NULL, stream_bytes, PROT_READ | PROT_WRITE,
                                 MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    check_lock("stream", shared, stream_bytes);
    void *clips = mmap(NULL, clip_bytes, PROT_READ | PROT_WRITE,
                       MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    check_lock("clips", clips, clip_bytes);
    munmap(clips, clip_bytes);
    if (!atomic_is_lock_free(&shared->switched)) return 2;
    fflush(stdout);

    pid_t reader = fork();
    if (reader < 0) return 2;
    if (reader == 0) {
        for (uint64_t position = 1; position <= iterations; ++position) {
            uint64_t face = position & 1;
            uint64_t marker = (face << 63) | position;
            while (atomic_load_explicit(&shared->switched, memory_order_acquire) != marker) {}
            if (atomic_load_explicit(&shared->sample[face], memory_order_relaxed) != position) _exit(3);
            atomic_store_explicit(&shared->acknowledged, marker, memory_order_release);
        }
        _exit(0);
    }
    for (uint64_t position = 1; position <= iterations; ++position) {
        uint64_t face = position & 1;
        uint64_t marker = (face << 63) | position;
        atomic_store_explicit(&shared->sample[face], position, memory_order_relaxed);
        atomic_store_explicit(&shared->switched, marker, memory_order_release);
        while (atomic_load_explicit(&shared->acknowledged, memory_order_acquire) != marker) {}
    }
    int status;
    if (waitpid(reader, &status, 0) != reader || !WIFEXITED(status) || WEXITSTATUS(status)) return 3;
    printf("lock-free uint64_t; two-process publish/read/ack completed %llu times\n",
           (unsigned long long)iterations);
    munmap(shared, stream_bytes);
}
