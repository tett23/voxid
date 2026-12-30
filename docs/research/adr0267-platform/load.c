#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t stop;
static volatile uint64_t spins[512];

static void on_stop(int signal_number) {
    (void)signal_number;
    stop = 1;
}

static void *burn(void *argument) {
    size_t slot = (size_t)argument;
    while (!stop) {
        spins[slot]++;
    }
    return NULL;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    long count = strtol(argv[1], NULL, 10);
    long duration = strtol(argv[2], NULL, 10);
    if (count < 1 || count > 512 || duration < 1 || duration > 1800) return 2;
    signal(SIGTERM, on_stop);
    signal(SIGINT, on_stop);
    pthread_t workers[512];
    long created = 0;
    for (; created < count; ++created) {
        int result = pthread_create(&workers[created], NULL, burn, (void *)(size_t)created);
        if (result) {
            fprintf(stderr, "pthread_create failed at %ld with %d\n", created, result);
            stop = 1;
            break;
        }
    }
    printf("pid=%ld workers=%ld duration=%ld\n", (long)getpid(), created, duration);
    fflush(stdout);
    for (long elapsed = 0; elapsed < duration && !stop; elapsed += 10) {
        sleep(10);
        double loads[3];
        if (getloadavg(loads, 3) == 3) {
            printf("elapsed=%ld load1=%.1f load5=%.1f load15=%.1f\n", elapsed + 10,
                   loads[0], loads[1], loads[2]);
            fflush(stdout);
        }
    }
    stop = 1;
    for (long index = 0; index < created; ++index) pthread_join(workers[index], NULL);
    puts("stopped");
    return created == count ? 0 : 3;
}
