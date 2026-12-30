# 高負荷時に Linux の流れ供給スレッドの起床が遅れる条件

## 概要

Linux CI で観測した 131.081 ms は、実時間優先度を取得できなかった試作スレッドの最大起床間隔だった。Colima で負荷を同程度のスレッド数比にすると、CPU クォータなしの通常優先度でも 131 ms を超えた。同じ VM で測定スレッドだけを `SCHED_FIFO` にすると、起床間隔の分布と runnable 待ちが改善した。元の CI の最大値を構成する個々の遅延は未分離である。

## 比較の出発点

共有メモリの[高負荷試作](2026-12-26-adr0267-linux-windows-timing.md)では、Linux の最大起床間隔は 131.081 ms、Windows は 5.842 ms だった。両者は 4 論理 CPU、250 本の負荷スレッド、5 ms の相対待機、600 秒の条件で同じ Rust コードを実行した。Linux の通常ユーザーは `SCHED_FIFO` を取得できず、`EPERM` が返った。Windows では MMCSS の `Pro Audio` を取得できた。[P1]

[macOS 実機試作](2026-12-26-adr0267-macos-timing.md)の最大 5.1 ms は、10 論理 CPU、260 本の nice 10 の負荷スレッド、Mach の実時間優先度という別の条件で得た。待機は前回の起床時刻に 5 ms を足して `mach_wait_until` に渡した。ここで比較する 3 OS の値はいずれも試作スレッドの起床間隔である。音声コールバックや実音声の途切れは測っていない。[P1]

## Linux のスケジューリング

Linux では普通のスレッドより `SCHED_FIFO` のスレッドが優先される。その設定には、許可された `RLIMIT_RTPRIO` または `CAP_SYS_NICE` などが関わる。CI の `EPERM` は優先度の変更に失敗したという観測である。優先度だけで最大値の差を説明できるかは、負荷設定を変えたときの検証で切り分ける。[P2]

製品の Linux タイマーループは `LinuxAudioWorkgroup::new()` で起動する。このコンストラクターは RTKit クライアントを渡さず、既存の Linux フォールバックが `SCHED_FIFO` を試す。実時間優先度を得られたかを起動時に記録し、通常ユーザーでも利用できる RTKit と同優先度下の条件を比較する余地がある。[P3]

## ローカルでの切り分け

Colima の Ubuntu 24.04.4 arm64 VM で、同じコンテナと 2 vCPU の cpuset を使い、通常ユーザー UID 1000 で検査した。コンテナには追加の capability やネットワークを与えなかった。負荷なし、および 125 本の常時 runnable スレッドを比較した。125 本 ÷ 2 vCPU は、元の Linux CI の 250 本 ÷ 4 vCPU と同じ比率である。各条件で 5 ms の単調時計を使い、6 秒間（30 秒の追試を除く）の実起床間隔と、タイマー期限からの遅延を記録した。表は代表値を平均せず、各試行の p99 と最大値を範囲で示す。

| 条件 | 回数 | 起床間隔 p99 | 最大起床間隔 | cgroup のスロットリング回数 |
| --- | ---: | ---: | ---: | ---: |
| 負荷なし、クォータなし、絶対期限 | 1 | 11.542 ms | 15.395 ms | 0 |
| 負荷なし、クォータなし、相対待機 | 1 | 13.117 ms | 22.344 ms | 0 |
| 125 本、nice 0、クォータなし、絶対期限 | 2 | 33.440〜42.513 ms | 185.866〜257.028 ms | 0 |
| 125 本、nice 10、クォータなし、絶対期限 | 2 | 42.001〜47.000 ms | 82.753〜117.801 ms | 0 |
| 125 本、nice 0、1 CPU 分のクォータ、絶対期限 | 2 | 68.080〜88.105 ms | 479.850〜658.346 ms | 61〜62 |
| 125 本、nice 10、1 CPU 分のクォータ、絶対期限 | 2 | 59.311〜64.807 ms | 82.559〜388.267 ms | 62〜65 |
| 125 本、nice 0、1 CPU 分のクォータ、相対待機 | 1 | 70.014 ms | 142.915 ms | 61 |
| 125 本、nice 10、1 CPU 分のクォータ、相対待機 | 1 | 58.266 ms | 92.997 ms | 61 |
| 125 本、nice 0、クォータなし、相対待機 30 秒 | 2 | 16.701〜19.561 ms | 250.024〜362.022 ms | 0 |
| 同じ負荷で測定スレッドだけ `SCHED_FIFO`、相対待機 30 秒 | 2 | 9.867〜11.239 ms | 40.145〜55.919 ms | 0 |

負荷なしの実時間優先度要求も `EPERM` で失敗した。通常優先度のまま負荷を足すと、クォータなしでも 131.081 ms を超える起床間隔が発生した。nice 0・クォータなしでは、測定スレッド自身の `schedstat` の runnable 待ちが累計 1.72〜1.81 秒となった。負荷なしでは 0.008〜0.010 秒だった。クォータなし・相対待機を 30 秒に延ばした最初の追試でも、実起床間隔が 100 ms を超えた回数は 5 回だった。この対照から、CPU クォータによるスロットリングが発生しない条件でも、通常優先度のスレッドには大きな遅れが生じうると分かる。

30 秒の対照では、コンテナに `--ulimit rtprio=1:1` を渡すと、UID 1000 の測定スレッドだけが `SCHED_FIFO` priority 1 を取得した。負荷スレッドは優先度の変更前に起動し、普通のスケジューリングポリシーと nice 0 を保った。通常優先度では 6.054〜6.741 秒だった測定スレッドの runnable 待ちは、`SCHED_FIFO` では 0.018〜0.052 秒だった。2 回目は実行順を FIFO から通常優先度に反転し、両方に同じ `rtprio` 上限を設定しても差が残った。この VM では、測定スレッドだけを実時間優先度にすると競合による待ちが減った。FIFO の最大起床間隔には 40 ms を超える外れ値が残った。[P2]

CPU クォータを追加した条件では、同じ nice 0 の負荷で p99 と最大値がともに増え、`cpu.stat` の `nr_throttled` も増えた。これはローカルで加えた別の制約の効果である。元の GitHub Actions 実行では cgroup の統計を採っていないため、131.081 ms をクォータの影響と特定する根拠はない。nice 10 はクォータなしで最大値を下げた一方、p99 は下がらなかった。短時間の最大値だけで優先度変更の効果を見積もると、尾部の発生頻度を見落とす。[P5]

絶対期限による待機は、前回の起床の遅れを次の周期の目標時刻に持ち越さない。コンテナでは絶対期限でも 131 ms を超える起床間隔が出た。タイマー方式の変更だけで runnable 待ちを解消できるとは判断できない。CI の 131.081 ms のうち、ゲストのスケジューリング、ホストによる vCPU の停止、タイマーの実装がそれぞれどれだけ寄与したかは未分離である。[P4]

## 再現

測定には既存の `gcc:14` の linux/arm64 イメージを使った。ローカルの再実行用イメージは `/private/tmp/voxid-linux-timing-gcc14-linux-arm64.tar.gz` に保存した。生の各起床間隔、期限からの差、集計は `/private/tmp/voxid-linux-timing-*.log` にある。コンテナは 2 vCPU の `--cpuset-cpus=0-1`、768 MiB のメモリ、ネットワークなし、capability なしで実行した。CPU クォータを設定する条件だけ `--cpus=1` を追加した。

イメージは 522,701,925 bytes、SHA-256 は `27e913fb8fe6d5c4ad6490fffad8e30cd4ec0db63558ab49f8ff22033dae1b0d`。元のイメージ ID は `sha256:5a07fd96b737548c7e4a006560bbec0b7b9ee49903d23b25d0241def7d372567`。イメージを読み込んだ後、末尾の C ソースを `/private/tmp/voxid-linux-timing-probe.c` に保存して実行する。ソースの SHA-256 は `b4da66b57fe6764e5b57158f9f7db9e1e0b79b82461b29cd307dc5217cb6bc75`。

```sh
gzip -dc /private/tmp/voxid-linux-timing-gcc14-linux-arm64.tar.gz |
  docker --context colima load

docker --context colima run --rm -i --pull never --network none \
  --user 1000:1000 --cap-drop ALL --security-opt no-new-privileges \
  --cpuset-cpus=0-1 --memory=768m --memory-swap=768m --pids-limit=192 \
  --ulimit rtprio=1:1 gcc:14 sh -c \
  'cat >/tmp/probe.c && gcc -O2 -pthread /tmp/probe.c -o /tmp/probe && exec /tmp/probe "$@"' \
  sh 30 relative 125 1 0 < /private/tmp/voxid-linux-timing-probe.c
```

最後の引数は順に秒数、待機方式、負荷スレッド数、測定スレッドの FIFO 要求の有無、負荷スレッドの nice 値である。通常優先度の比較では FIFO 要求を `0` にする。

## 参考文献

- [P1] tett23、[Linux・Windows の測定ログ](https://github.com/tett23/voxid/actions/runs/51891172250)、[CI の測定ソース](adr0267-platform/ci-probe.rs)、[macOS の測定ソース](adr0267-platform/legacy-macos-trial.c)。
- [P2] Linux man-pages、[sched(7)](https://man7.org/linux/man-pages/man7/sched.7.html) の `SCHED_FIFO` と権限の節、[sched_setscheduler(2)](https://man7.org/linux/man-pages/man2/sched_setscheduler.2.html) の `EPERM`。
- [P3] tett23、コミット `8c7469b`、[Linux のタイマーループ](../../crates/voxid/src/io.rs) の `LinuxAudioWorkgroup::new` 呼び出しと、[スケジューリング実装](../../crates/voxid/src/rt_workgroup.rs)。
- [P4] Linux man-pages、[clock_nanosleep(2)](https://man7.org/linux/man-pages/man2/clock_nanosleep.2.html) の `TIMER_ABSTIME` と NOTES。Rust Project、[`thread::sleep`](https://doc.rust-lang.org/std/thread/fn.sleep.html)。
- [P5] Linux Kernel、[Control Group v2 の CPU Interface Files](https://docs.kernel.org/admin-guide/cgroup-v2.html#cpu-interface-files) の `cpu.max` と `cpu.stat`。

## プローブのソース

```c
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

#define PERIOD_NS 5000000LL
#define MAX_WORKERS 125
static atomic_int stop_load;
static int load_nice;
static atomic_int actual_nice[MAX_WORKERS];
static atomic_int worker_policy[MAX_WORKERS];

static void cpu_stat(unsigned long long *events, unsigned long long *usec) {
    FILE *file = fopen("/sys/fs/cgroup/cpu.stat", "r");
    char key[64];
    unsigned long long value;
    *events = *usec = 0;
    if (!file) return;
    while (fscanf(file, "%63s %llu", key, &value) == 2) {
        if (!strcmp(key, "nr_throttled")) *events = value;
        if (!strcmp(key, "throttled_usec")) *usec = value;
    }
    fclose(file);
}

static void thread_schedstat(unsigned long long *runtime_ns,
                             unsigned long long *wait_ns,
                             unsigned long long *slices) {
    FILE *file = fopen("/proc/thread-self/schedstat", "r");
    *runtime_ns = *wait_ns = *slices = 0;
    if (!file) return;
    fscanf(file, "%llu %llu %llu", runtime_ns, wait_ns, slices);
    fclose(file);
}

static int64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}

static void *burn(void *unused) {
    int index = (int)(intptr_t)unused;
    if (load_nice) nice(load_nice);
    atomic_store(&actual_nice[index], getpriority(PRIO_PROCESS, 0));
    atomic_store(&worker_policy[index], sched_getscheduler(0));
    volatile uint64_t spins = 0;
    while (!atomic_load_explicit(&stop_load, memory_order_relaxed)) spins++;
    return NULL;
}

static int compare_i64(const void *a, const void *b) {
    int64_t x = *(const int64_t *)a, y = *(const int64_t *)b;
    return (x > y) - (x < y);
}

static double percentile_ms(int64_t *samples, size_t n, double pct) {
    qsort(samples, n, sizeof(*samples), compare_i64);
    size_t index = (size_t)((n - 1) * pct);
    return samples[index] / 1000000.0;
}

int main(int argc, char **argv) {
    if (argc != 6) return 2;
    int seconds = atoi(argv[1]), absolute = strcmp(argv[2], "absolute") == 0;
    int workers = atoi(argv[3]), request_rt = atoi(argv[4]);
    load_nice = atoi(argv[5]);
    if (seconds < 1 || seconds > 60 || workers < 0 || workers > MAX_WORKERS ||
        (strcmp(argv[2], "relative") && strcmp(argv[2], "absolute")) ||
        (load_nice != 0 && load_nice != 10)) return 2;
    size_t capacity = (size_t)seconds * 400 + 100;
    int64_t *gaps = calloc(capacity, sizeof(*gaps));
    int64_t *late = calloc(capacity, sizeof(*late));
    if (!gaps || !late) return 3;
    unsigned long long throttle_events_before, throttle_usec_before;
    unsigned long long throttle_events_after, throttle_usec_after;
    cpu_stat(&throttle_events_before, &throttle_usec_before);
    pthread_t load[MAX_WORKERS];
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 65536);
    for (int i = 0; i < workers; i++) {
        int error = pthread_create(&load[i], &attr, burn, (void *)(intptr_t)i);
        if (error) { fprintf(stderr, "pthread_create index=%d error=%d\n", i, error); return 5; }
    }
    pthread_attr_destroy(&attr);
    struct sched_param sp = {.sched_priority = 1};
    errno = 0;
    int rt_error = request_rt ? sched_setscheduler(0, SCHED_FIFO, &sp) : 0;
    int rt_errno = errno;
    int policy = sched_getscheduler(0);
    unsigned long long runtime_before, wait_before, slices_before;
    unsigned long long runtime_after, wait_after, slices_after;
    thread_schedstat(&runtime_before, &wait_before, &slices_before);
    int64_t start = now_ns(), previous = start, deadline = start + PERIOD_NS;
    int64_t finish = start + (int64_t)seconds * 1000000000LL;
    size_t count = 0, over10 = 0, over50 = 0, over100 = 0, missed = 0;
    while (now_ns() < finish && count < capacity) {
        struct timespec ts;
        int64_t target = absolute ? deadline : PERIOD_NS;
        ts.tv_sec = target / 1000000000LL;
        ts.tv_nsec = target % 1000000000LL;
        int sleep_error = clock_nanosleep(CLOCK_MONOTONIC,
                                          absolute ? TIMER_ABSTIME : 0, &ts, NULL);
        if (sleep_error) { fprintf(stderr, "clock_nanosleep=%d\n", sleep_error); return 4; }
        int64_t current = now_ns();
        int64_t gap = current - previous;
        int64_t lateness = current - (absolute ? deadline : previous + PERIOD_NS);
        gaps[count] = gap;
        late[count] = lateness;
        count++;
        over10 += gap > 10000000LL;
        over50 += gap > 50000000LL;
        over100 += gap > 100000000LL;
        previous = current;
        if (absolute) {
            deadline += PERIOD_NS;
            while (deadline <= current) { deadline += PERIOD_NS; missed++; }
        }
    }
    thread_schedstat(&runtime_after, &wait_after, &slices_after);
    atomic_store_explicit(&stop_load, 1, memory_order_relaxed);
    for (int i = 0; i < workers; i++) pthread_join(load[i], NULL);
    cpu_stat(&throttle_events_after, &throttle_usec_after);
    puts("sample,gap_ns,lateness_ns");
    for (size_t i = 0; i < count; i++)
        printf("%zu,%lld,%lld\n", i, (long long)gaps[i], (long long)late[i]);
    printf("uid=%ld mode=%s workers=%d worker_nice=%d actual_nice=%d worker_policy=%d rt_request=%d rt_error=%d rt_errno=%d policy=%d seconds=%d samples=%zu missed=%zu throttle_events=%llu throttle_usec=%llu\n",
           (long)getuid(), argv[2], workers, load_nice,
           workers ? atomic_load(&actual_nice[0]) : -1,
           workers ? atomic_load(&worker_policy[0]) : -1,
           request_rt, rt_error, rt_errno,
           policy, seconds, count, missed,
           throttle_events_after - throttle_events_before,
           throttle_usec_after - throttle_usec_before);
    printf("gap_ms p50=%.3f p99=%.3f max=%.3f over10=%zu over50=%zu over100=%zu\n",
           percentile_ms(gaps, count, 0.50), percentile_ms(gaps, count, 0.99), gaps[count-1] / 1000000.0,
           over10, over50, over100);
    printf("late_ms p50=%.3f p99=%.3f max=%.3f\n",
           percentile_ms(late, count, 0.50), percentile_ms(late, count, 0.99), late[count-1] / 1000000.0);
    printf("schedstat runtime_ns=%llu wait_ns=%llu slices=%llu\n",
           runtime_after - runtime_before, wait_after - wait_before,
           slices_after - slices_before);
    free(gaps); free(late);
    return 0;
}
```
